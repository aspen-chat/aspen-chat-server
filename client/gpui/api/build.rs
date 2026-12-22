//! Generates the GPUI client's typed view of the REST API from `openapi.yaml`, the document the
//! server writes (`cargo run -- --gen-openapi-schema`, or `pnpm codegen:regen` in `client/`), as
//! the TypeScript client's `openapi-fetch` types are generated from it:
//!
//! - every component schema becomes a Rust type, except those `aspen_wire` already defines
//!   (the `message_gen` records and requests, the ids, and every other type of its own), which
//!   are used as they are, so a record is one type on both sides of the wire;
//! - a write's answer with what it sideloads beside the record (`SideloadedWrite_Community`) is
//!   `aspen_wire::Created`, the record's own type with `included`, as a `create` event's is;
//! - every operation becomes a function taking its path parameters, a query struct, and its body,
//!   and returning a [`Call`] typed by what it answers, so a server change to an endpoint fails
//!   to compile here;
//! - every enum typify writes for a string schema reads a value it does not know as
//!   `Unrecognized`, as `aspen_wire`'s `#[open]` enums do in this client (`unknown_values`);
//! - every union whose options a field of their own tells apart (`LoginResult`'s `status`) becomes
//!   an enum tagged by that field, a variant to each option and `Unrecognized` for one it does not
//!   know, where typify would write variants it numbers and tries in turn;
//! - a test made here from both schema documents holds every string enum and every such union
//!   they name to reading what it does not know;
//! - every field of a `PATCH` body that `null` clears is an `Option<Option<T>>`, as
//!   `message_gen`'s update requests are, so a patch can say "unchanged", "set", and "cleared";
//! - every property a schema requires that the oldest deployment the client reads does not send
//!   (`baseline.json`, written by `baseline.py`) may be absent: `None` when it is, so a read from
//!   an older deployment never fails for want of it and the code reading it says what its
//!   absence shows.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use serde_json::Value;
use syn::ext::IdentExt as _;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("../../..");
    let openapi_path = root.join("openapi.yaml");
    let events_path = root.join("event_schema.json");
    let wire_src = root.join("server/wire/src");
    println!("cargo::rerun-if-changed={}", openapi_path.display());
    println!("cargo::rerun-if-changed={}", events_path.display());
    println!("cargo::rerun-if-changed={}", wire_src.display());
    let text = std::fs::read_to_string(&openapi_path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}. Write the schemas first: `pnpm codegen:regen` in client/, or \
             `cargo run -- --gen-openapi-schema` at the repository's root.",
            openapi_path.display()
        )
    });
    let document: Value = serde_yaml_ng::from_str(&text).expect("openapi.yaml is YAML");
    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("openapi.yaml has components.schemas");

    let wire = wire_types(&wire_src);
    let mut replaced = BTreeMap::new();
    for name in schemas.keys() {
        if let Some(path) = wire.get(name) {
            replaced.insert(name.clone(), path.clone());
        }
    }
    let mut written = Vec::new();
    for (name, schema) in schemas {
        if let Some(record) = written_with_included(schema) {
            let path = replaced.get(record).unwrap_or_else(|| {
                panic!("{name} answers a write of {record}, which aspen_wire does not define")
            });
            let path = format!("::aspen_wire::Created<::{path}, crate::Included>");
            // Operations name their answers by typify's names, which the replacement leaves
            // unwritten.
            let alias = format_ident!("{}", type_name(name));
            let ty: syn::Type = syn::parse_str(&path).expect("a written record's type parses");
            written.push(quote! { pub type #alias = #ty; });
            replaced.insert(name.clone(), path);
        }
    }

    let baseline_path = manifest.join("baseline.json");
    println!("cargo::rerun-if-changed={}", baseline_path.display());
    let baseline: BTreeMap<String, BTreeSet<String>> = serde_json::from_str(
        &std::fs::read_to_string(&baseline_path)
            .unwrap_or_else(|e| panic!("{}: {e}", baseline_path.display())),
    )
    .expect("baseline.json maps each schema to the properties it requires");

    let mut typed = schemas.clone();
    let unions = open_unions(&mut typed, &mut replaced);
    let late = late_fields(&typed, schemas, &replaced, &baseline);
    let types = generate_types(
        &typed,
        &replaced,
        cleared_fields(&document, &replaced),
        late,
    );
    let operations = generate_operations(&document, schemas);
    let events: Value = serde_json::from_str(
        &std::fs::read_to_string(&events_path)
            .unwrap_or_else(|e| panic!("{}: {e}", events_path.display())),
    )
    .expect("event_schema.json is JSON");
    let open_enums = open_enum_test(schemas, &events, &replaced, &wire);
    let from_wire: BTreeMap<&String, &String> = replaced
        .iter()
        .filter(|(_, path)| path.starts_with("aspen_wire::"))
        .collect();
    let replaced_names: Vec<&&String> = from_wire.keys().collect();
    let replaced_paths: Vec<syn::Path> = from_wire
        .values()
        .map(|p| syn::parse_str(p).expect("a wire path parses"))
        .collect();
    let file = quote! {
        #(pub use #replaced_paths;)*
        /// The component schemas `aspen_wire` defines, used as its own types.
        pub const FROM_WIRE: &[&str] = &[#(#replaced_names),*];
        #(#written)*
        #types
        #unions
        /// One function per operation of the API, by its `operationId`.
        pub mod operations {
            #[allow(unused_imports)]
            use super::*;
            #operations
        }
        #open_enums
    };
    let file: syn::File = syn::parse2(file).expect("generated code parses");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("api.rs");
    std::fs::write(out, prettyplease::unparse(&file)).unwrap();
}

/// The record a write's answer holds, when `schema` is that answer with what it sideloads beside
/// the record's fields (`api::include::SideloadedWrite`): `allOf` the record and an object of
/// `included` alone. It is read as `aspen_wire::Created`, the record's own type with `included`,
/// as a `create` event carries its sideloads, where typify would copy the record's fields into a
/// type of its own.
fn written_with_included(schema: &Value) -> Option<&str> {
    let [record, beside] = schema.get("allOf")?.as_array()?.as_slice() else {
        return None;
    };
    let record = record
        .get("$ref")?
        .as_str()?
        .strip_prefix("#/components/schemas/")?;
    let properties = beside.get("properties")?.as_object()?;
    let included = properties.get("included")?.get("$ref")?.as_str()?;
    (properties.len() == 1 && included == "#/components/schemas/Included").then_some(record)
}

/// Every type `aspen_wire` defines, by name, with its path: the records and requests
/// `message_gen` makes (by its own lists), the ids `id_type!` makes, and each `pub struct`,
/// `pub enum`, and `pub type` written in its sources.
fn wire_types(src: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let requests: BTreeSet<String> = aspen_wire::message_enum::request::names()
        .into_iter()
        .collect();
    for (name, _) in aspen_wire::message_enum::schemas() {
        let path = if requests.contains(&name) {
            format!("aspen_wire::message_enum::request::{name}")
        } else {
            format!("aspen_wire::message_enum::{name}")
        };
        found.insert(name, path);
    }
    scan(src, &["aspen_wire".to_owned()], true, &mut found);
    found
}

fn scan(dir: &Path, module: &[String], is_root: bool, found: &mut BTreeMap<String, String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let mut inner = module.to_vec();
            inner.push(name);
            scan(&path, &inner, false, found);
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let mut file_module = module.to_vec();
        if !(stem == "mod" || (is_root && stem == "lib")) {
            file_module.push(stem.to_owned());
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let file = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        items(&file.items, &file_module, found);
    }
}

fn items(list: &[syn::Item], module: &[String], found: &mut BTreeMap<String, String>) {
    let public = |vis: &syn::Visibility| matches!(vis, syn::Visibility::Public(_));
    let note = |found: &mut BTreeMap<String, String>, name: String| {
        let path = format!("{}::{name}", module.join("::"));
        found.entry(name).or_insert(path);
    };
    for item in list {
        match item {
            syn::Item::Struct(s) if public(&s.vis) => note(found, s.ident.to_string()),
            syn::Item::Enum(e) if public(&e.vis) => note(found, e.ident.to_string()),
            syn::Item::Type(t) if public(&t.vis) => note(found, t.ident.to_string()),
            syn::Item::Mod(m) if public(&m.vis) => {
                if let Some((_, inner)) = &m.content {
                    let mut path = module.to_vec();
                    path.push(m.ident.to_string());
                    items(inner, &path, found);
                }
            }
            syn::Item::Macro(m) => {
                let name = m.mac.path.segments.last().map(|s| s.ident.to_string());
                if name.as_deref() == Some("id_type") {
                    if let Ok(ident) = m.mac.parse_body::<syn::Ident>() {
                        note(found, ident.to_string());
                    }
                } else if name.as_deref() == Some("bitflags") {
                    // `pub struct Name: u64 { … }` inside `bitflags!`: the identifier after `struct`.
                    let mut tokens = m.mac.tokens.clone().into_iter();
                    while let Some(token) = tokens.next() {
                        if let proc_macro2::TokenTree::Ident(word) = &token
                            && word == "struct"
                            && let Some(proc_macro2::TokenTree::Ident(name)) = tokens.next()
                        {
                            note(found, name.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn generate_types(
    schemas: &serde_json::Map<String, Value>,
    replaced: &BTreeMap<String, String>,
    cleared: BTreeMap<String, BTreeSet<String>>,
    late: BTreeMap<String, BTreeSet<String>>,
) -> TokenStream {
    let text = serde_json::to_string(schemas)
        .unwrap()
        .replace("#/components/schemas/", "#/definitions/");
    let definitions: Value = serde_json::from_str(&text).unwrap();
    let root = serde_json::json!({ "definitions": definitions });
    let root: schemars::schema::RootSchema =
        serde_json::from_value(root).expect("component schemas read as JSON Schema");
    let mut settings = typify::TypeSpaceSettings::default();
    for (name, path) in replaced {
        settings.with_replacement(type_name(name), path, std::iter::empty());
    }
    let mut space = typify::TypeSpace::new(&settings);
    space
        .add_root_schema(root)
        .expect("typify takes the component schemas");
    let types = space
        .to_stream()
        .expect("typify writes the component schemas");
    let mut file: syn::File = syn::parse2(types).expect("typify's code parses");
    syn::visit_mut::VisitMut::visit_file_mut(&mut AbsentLists, &mut file);
    let mut patches = MergePatches(cleared);
    syn::visit_mut::VisitMut::visit_file_mut(&mut patches, &mut file);
    assert!(
        patches.0.is_empty(),
        "typify wrote no field for these merge patch properties: {:?}",
        patches.0
    );
    let mut late = LateFields(late);
    syn::visit_mut::VisitMut::visit_file_mut(&mut late, &mut file);
    assert!(
        late.0.is_empty(),
        "typify wrote no field for these properties the baseline lacks: {:?}",
        late.0
    );
    open_string_enums(&mut file);
    quote!(#file)
}

/// Gives each enum typify writes for a string schema (every variant a unit) the `Unrecognized`
/// variant `aspen_wire`'s `#[open]` gives its own, and takes its `Display` away, as
/// `wire_name_traits!` has none in this client: an unrecognized value has no name, so the client
/// shows each value in words of its own and cannot show one by its wire name by mistake.
fn open_string_enums(file: &mut syn::File) {
    let mut opened = BTreeSet::new();
    for item in &mut file.items {
        let syn::Item::Enum(item) = item else {
            continue;
        };
        if item.variants.is_empty() {
            continue;
        }
        assert!(
            item.variants
                .iter()
                .all(|variant| matches!(variant.fields, syn::Fields::Unit)),
            "typify wrote {} as a union of its own, which reads no option a newer deployment adds; \
             name the schema as a component whose options one field tells apart (`open_unions`)",
            item.ident
        );
        assert!(
            item.variants
                .iter()
                .all(|variant| variant.ident != "Unrecognized"),
            "{} already has a variant named Unrecognized",
            item.ident
        );
        item.variants.push(syn::parse_quote! {
            /// A value this build does not know, from a newer deployment. It is never written.
            #[serde(other, skip_serializing)]
            Unrecognized
        });
        opened.insert(item.ident.clone());
    }
    file.items.retain(|item| {
        let syn::Item::Impl(implementation) = item else {
            return true;
        };
        let displays = implementation
            .trait_
            .as_ref()
            .is_some_and(|(_, path, _)| path.segments.last().is_some_and(|last| last.ident == "Display"));
        let of_opened = matches!(
            &*implementation.self_ty,
            syn::Type::Path(path) if path.path.get_ident().is_some_and(|ident| opened.contains(ident))
        );
        !(displays && of_opened)
    });
}

/// A union whose options each name themselves in one field, as utoipa writes an enum serde tags.
struct TaggedUnion {
    /// The field's name.
    tag: String,
    /// The name each option gives itself in it.
    names: Vec<String>,
}

/// The one string `schema` takes, as utoipa (a one-valued `enum`) and schemars (a `const`) write
/// a tag.
fn only_value(schema: &Value) -> Option<&str> {
    match schema.get("enum").and_then(Value::as_array) {
        Some(values) => match values.as_slice() {
            [value] => value.as_str(),
            _ => None,
        },
        None => schema.get("const").and_then(Value::as_str),
    }
}

/// The options of a union, without the `null` of an optional one.
fn union_options(schema: &Value) -> Vec<&Value> {
    ["oneOf", "anyOf"]
        .iter()
        .filter_map(|key| schema.get(*key)?.as_array())
        .flatten()
        .filter(|option| option.get("type").and_then(Value::as_str) != Some("null"))
        .collect()
}

/// `option`'s own objects: itself, or each part of its `allOf`.
fn option_parts(option: &Value) -> Vec<&Value> {
    match option.get("allOf").and_then(Value::as_array) {
        Some(parts) => parts.iter().collect(),
        None => vec![option],
    }
}

/// How `schema`'s options are told apart, when it is a union of objects with one field that names
/// each.
fn tagged_union(schema: &Value) -> Option<TaggedUnion> {
    let options = union_options(schema);
    if options.len() < 2 {
        return None;
    }
    let tags_of = |option: &Value| -> BTreeMap<String, String> {
        option_parts(option)
            .into_iter()
            .filter_map(|part| part.get("properties")?.as_object())
            .flatten()
            .filter_map(|(name, value)| Some((name.clone(), only_value(value)?.to_owned())))
            .collect()
    };
    let tags: Vec<BTreeMap<String, String>> = options.into_iter().map(tags_of).collect();
    tags[0].keys().find_map(|tag| {
        let names: Vec<String> = tags
            .iter()
            .map(|of_option| of_option.get(tag).cloned())
            .collect::<Option<_>>()?;
        let distinct = names.iter().collect::<BTreeSet<_>>().len() == names.len();
        distinct.then(|| TaggedUnion {
            tag: tag.clone(),
            names,
        })
    })
}

/// `part` of an option, without the field that names it; `None` when that leaves nothing.
fn without_tag(part: &Value, tag: &str) -> Option<Value> {
    let mut part = part.clone();
    let object = part.as_object_mut().expect("an option is an object schema");
    if let Some(Value::Array(required)) = object.get_mut("required") {
        required.retain(|name| name != tag);
    }
    let Some(Value::Object(properties)) = object.get_mut("properties") else {
        return Some(part);
    };
    properties.remove(tag);
    (!properties.is_empty()).then_some(part)
}

/// Writes each component that is a union told apart by a field, but for those `aspen_wire`
/// defines, as an enum of this crate's: tagged by that field, each option a variant holding the
/// record it carries beside the field, and an option this build does not know `Unrecognized`. An
/// option that is a component with the field added (`signedIn`, a `LoginResponse`) holds that
/// component's type; one with fields of its own becomes a schema named for the union and the
/// option (`DeviceLinkClaimScanned`), put among `schemas` for typify to write. Each union is
/// added to `replaced`, so typify names this crate's enum where a schema refers to it.
fn open_unions(
    schemas: &mut serde_json::Map<String, Value>,
    replaced: &mut BTreeMap<String, String>,
) -> TokenStream {
    let doc = |schema: &Value| -> Option<String> {
        Some(format!(" {}", schema.get("description")?.as_str()?))
    };
    let mut written = TokenStream::new();
    for (name, schema) in schemas.clone() {
        if replaced.contains_key(&name) {
            continue;
        }
        let Some(TaggedUnion { tag, names }) = tagged_union(&schema) else {
            continue;
        };
        let ident = format_ident!("{}", type_name(&name));
        let mut variants = TokenStream::new();
        for (option, value) in union_options(&schema).into_iter().zip(&names) {
            let variant = format_ident!("{}", value.to_upper_camel_case());
            assert!(
                variant != "Unrecognized",
                "{name} has an option named {value}, the name an unknown one takes"
            );
            let parts: Vec<Value> = option_parts(option)
                .into_iter()
                .filter_map(|part| without_tag(part, &tag))
                .collect();
            let holds = match parts.as_slice() {
                [] => None,
                [part] => Some(match part.get("$ref").and_then(Value::as_str) {
                    Some(reference) => {
                        let of = reference.trim_start_matches("#/components/schemas/");
                        format_ident!("{}", type_name(of))
                    }
                    None => {
                        let of = option_schema_name(&name, value);
                        let held = schemas.insert(of.clone(), part.clone());
                        assert!(
                            held.is_none(),
                            "{name}'s {value} would be written as {of}, which is a schema already"
                        );
                        format_ident!("{of}")
                    }
                }),
                _ => panic!("{name}'s {value} joins several records, which no variant here holds"),
            };
            let holds = holds.map(|of| quote!((#of)));
            let doc = doc(option).into_iter();
            variants.extend(quote! {
                #(#[doc = #doc])*
                #[serde(rename = #value)]
                #variant #holds,
            });
        }
        let doc = doc(&schema).into_iter();
        written.extend(quote! {
            #(#[doc = #doc])*
            #[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
            #[serde(tag = #tag)]
            pub enum #ident {
                #variants
                /// An option this build does not know, from a newer deployment. It is never
                /// written.
                #[serde(other, skip_serializing)]
                Unrecognized,
            }
        });
        replaced.insert(name, format!("crate::{ident}"));
    }
    written
}

/// The name [`open_unions`] writes the option `value` of the union `union` under, where the option
/// holds fields of its own.
fn option_schema_name(union: &str, value: &str) -> String {
    format!("{}{}", type_name(union), value.to_upper_camel_case())
}

/// Whether a schema is a string enum: `enum` of strings, or a `oneOf` of such and of `const`
/// strings, as utoipa and schemars write an enum whose variants are documented.
fn is_string_enum(schema: &Value) -> bool {
    let strings = |schema: &Value| {
        schema
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|values| !values.is_empty() && values.iter().all(Value::is_string))
            || schema.get("const").is_some_and(Value::is_string)
    };
    strings(schema)
        || schema
            .get("oneOf")
            .and_then(Value::as_array)
            .is_some_and(|options| !options.is_empty() && options.iter().all(strings))
}

/// The unions of `event_schema.json` whose types stay closed, and why. The events about a record
/// (`MessageEvent`), each an option of `ServerEvent`, are closed as `ServerEvent` is.
const CLOSED: &[(&str, Closed)] = &[
    ("ServerMessage", Closed::ReadByItsKind),
    ("ServerEvent", Closed::ReadByItsKind),
    ("EphemeralEvent", Closed::ReadByItsKind),
    ("ClientMessage", Closed::OnlyWritten),
];

/// Why a union of the event stream needs no `Unrecognized`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Closed {
    /// The stream reads the kind before the rest and passes over one this build lacks, so no
    /// value of one reaches the type: `aspen_client_core`'s
    /// `every_kind_the_stream_tells_apart_is_passed_over_when_unknown` holds each to it.
    ReadByItsKind,
    /// The client writes it and the deployment reads it.
    OnlyWritten,
}

/// A test holding every string enum and every union told apart by a field the two schema
/// documents name, in `openapi.yaml`'s components and `event_schema.json`'s definitions, to read a
/// value no deployment sends as its type's unrecognized value: refused by none, and never written
/// back as something else. They are found in the documents, so one the server adds is held without
/// a list to extend; only the event stream's own ([`CLOSED`]) are left out.
fn open_enum_test(
    schemas: &serde_json::Map<String, Value>,
    events: &Value,
    replaced: &BTreeMap<String, String>,
    wire: &BTreeMap<String, String>,
) -> TokenStream {
    let definitions = events
        .get("$defs")
        .or_else(|| events.get("definitions"))
        .and_then(Value::as_object)
        .expect("event_schema.json has definitions");
    for (name, _) in CLOSED {
        assert!(
            definitions
                .get(*name)
                .is_some_and(|schema| tagged_union(schema).is_some()),
            "event_schema.json has no union {name}, which CLOSED names"
        );
    }
    let record_events: BTreeSet<&str> = union_options(&definitions["ServerEvent"])
        .into_iter()
        .filter_map(|event| event.get("$ref")?.as_str())
        .filter_map(|reference| reference.rsplit('/').next())
        .collect();
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    let mut unions: BTreeMap<String, String> = BTreeMap::new();
    let mut tags: BTreeMap<String, String> = BTreeMap::new();
    for (name, schema) in schemas.iter().chain(definitions) {
        let union = tagged_union(schema);
        if !is_string_enum(schema) && union.is_none() {
            continue;
        }
        let closed = CLOSED.iter().any(|(closed, _)| closed == name)
            || record_events.contains(name.as_str());
        if closed {
            assert!(
                !schemas.contains_key(name),
                "{name} is left closed for the event stream, and openapi.yaml names it too"
            );
            continue;
        }
        let path = if schemas.contains_key(name) {
            replaced
                .get(name)
                .cloned()
                .unwrap_or_else(|| format!("crate::{}", type_name(name)))
        } else {
            wire.get(name).cloned().unwrap_or_else(|| {
                panic!("event_schema.json's {name} is no type aspen_wire defines")
            })
        };
        match union {
            Some(TaggedUnion { tag, .. }) => {
                tags.insert(name.clone(), tag);
                unions.insert(name.clone(), path);
            }
            None => {
                found.insert(name.clone(), path);
            }
        }
    }
    assert!(
        found.contains_key("ChannelType") && found.contains_key("ProblemCode"),
        "the walk found none of the string enums it is known to have: {found:?}"
    );
    assert!(
        unions.contains_key("CardValue") && unions.contains_key("LoginResult"),
        "the walk found none of the unions it is known to have: {unions:?}"
    );
    let union_names: Vec<&String> = unions.keys().collect();
    let union_tags: Vec<&String> = tags.values().collect();
    let union_paths: Vec<syn::Path> = unions
        .values()
        .map(|path| syn::parse_str(path).expect("a type path parses"))
        .collect();
    let names: Vec<&String> = found.keys().collect();
    let paths: Vec<syn::Path> = found
        .values()
        .map(|path| syn::parse_str(path).expect("a type path parses"))
        .collect();
    quote! {
        #[cfg(test)]
        mod open_enums {
            fn reads<T: ::serde::de::DeserializeOwned + ::serde::Serialize>() -> bool {
                let value = ::serde_json::json!("aValueNoDeploymentSends");
                ::serde_json::from_value::<T>(value.clone()).is_ok_and(|read| {
                    ::serde_json::to_value(&read).map_or(true, |written| written == value)
                })
            }

            #[test]
            fn every_string_enum_the_schemas_name_reads_a_value_it_does_not_know() {
                let refused: ::std::vec::Vec<&str> = [#((#names, reads::<#paths>())),*]
                    .into_iter()
                    .filter(|(_, read)| !read)
                    .map(|(name, _)| name)
                    .collect();
                assert!(
                    refused.is_empty(),
                    "refused or rewrote a value it does not know: {refused:?}"
                );
            }

            /// Whether a union reads an option it does not know, whatever that option carries, and
            /// never writes it.
            fn reads_option<T: ::serde::de::DeserializeOwned + ::serde::Serialize>(
                tag: &str,
            ) -> bool {
                [::serde_json::json!({}), ::serde_json::json!({ "more": [1, { "text": null }] })]
                    .into_iter()
                    .all(|mut value| {
                        value[tag] = ::serde_json::json!("anOptionNoDeploymentSends");
                        ::serde_json::from_value::<T>(value)
                            .is_ok_and(|read| ::serde_json::to_value(&read).is_err())
                    })
            }

            #[test]
            fn every_union_the_schemas_name_reads_an_option_it_does_not_know() {
                let closed: ::std::vec::Vec<&str> =
                    [#((#union_names, reads_option::<#union_paths>(#union_tags))),*]
                        .into_iter()
                        .filter(|(_, read)| !read)
                        .map(|(name, _)| name)
                        .collect();
                assert!(
                    closed.is_empty(),
                    "refused or wrote an option it does not know: {closed:?}"
                );
            }
        }
    }
}

/// Gives each optional list its absence back. Typify writes a property that is not required and
/// holds an array as a `Vec` that defaults to empty, but the API tells absent from empty: a
/// sideload's key is present exactly when the caller asked for it (`Included`), and a store
/// replaces what it holds of a relationship only when the read brought that relationship. So such
/// a field is `Option<Vec<_>>`, `None` when the key was absent.
struct AbsentLists;

impl syn::visit_mut::VisitMut for AbsentLists {
    fn visit_field_mut(&mut self, field: &mut syn::Field) {
        let is_vec = matches!(
            &field.ty,
            syn::Type::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == "Vec")
        );
        if !is_vec {
            return;
        }
        let mut optional = false;
        for attribute in &mut field.attrs {
            if !attribute.path().is_ident("serde") {
                continue;
            }
            let mut metas = attribute
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                )
                .expect("typify's serde attributes parse");
            for meta in &mut metas {
                let syn::Meta::NameValue(pair) = meta else {
                    continue;
                };
                let skips_empty = pair.path.is_ident("skip_serializing_if")
                    && matches!(
                        &pair.value,
                        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. })
                            if text.value() == "::std::vec::Vec::is_empty"
                    );
                if skips_empty {
                    pair.value = syn::parse_quote!("::std::option::Option::is_none");
                    optional = true;
                }
            }
            *attribute = syn::parse_quote!(#[serde(#metas)]);
        }
        if optional {
            let ty = &field.ty;
            field.ty = syn::parse_quote!(::std::option::Option<#ty>);
        }
    }
}

/// The properties each schema this crate generates requires beyond those the baseline says the
/// oldest deployment the client reads sends, by typify's name for the schema and the property's
/// name on the wire. `typed` holds the schemas [`open_unions`] wrote for a union's options, which
/// the baseline names as it does (`baseline.py`), so an option's late field is let be absent too.
/// A schema the baseline does not name is newer than it, and comes only from deployments that
/// send it whole.
fn late_fields(
    typed: &serde_json::Map<String, Value>,
    schemas: &serde_json::Map<String, Value>,
    replaced: &BTreeMap<String, String>,
    baseline: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    // `baseline.py` names every union's options, those of the unions `aspen_wire` defines too,
    // which this crate writes no schema for.
    let options: BTreeSet<String> = schemas
        .iter()
        .filter_map(|(name, schema)| Some((name, tagged_union(schema)?)))
        .flat_map(|(name, union)| {
            union
                .names
                .iter()
                .map(|value| option_schema_name(name, value))
                .collect::<Vec<_>>()
        })
        .collect();
    for name in baseline.keys() {
        assert!(
            typed.contains_key(name) || options.contains(name),
            "baseline.json names {name}, which openapi.yaml does not have; if it was renamed, \
             rename it in baseline.json"
        );
    }
    let mut late = BTreeMap::new();
    for (name, schema) in typed {
        if replaced.contains_key(name) {
            continue;
        }
        let Some(sent) = baseline.get(name) else {
            continue;
        };
        let required: BTreeSet<String> = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if let Some(loosened) = sent.difference(&required).next() {
            panic!(
                "openapi.yaml no longer requires {name}.{loosened}, which the baseline says every \
                 deployment sends: within a version nothing required is taken away \
                 (spec/federation.md)"
            );
        }
        let fields: BTreeSet<String> = required.difference(sent).cloned().collect();
        if !fields.is_empty() {
            late.insert(type_name(name), fields);
        }
    }
    late
}

/// Lets each property in [`late_fields`] be absent: a field typify writes as `T` becomes an
/// `Option<T>`, and one it writes as `Option<T>` for a nullable property an
/// `Option<Option<T>>` read by `aspen_wire::double_option`, whose `Some(None)` is `null`. Each
/// field it changes is taken from the map, so what is left names a property typify wrote no
/// field for.
struct LateFields(BTreeMap<String, BTreeSet<String>>);

impl syn::visit_mut::VisitMut for LateFields {
    fn visit_item_struct_mut(&mut self, item: &mut syn::ItemStruct) {
        let name = item.ident.to_string();
        let Some(properties) = self.0.get_mut(&name) else {
            return;
        };
        for field in &mut item.fields {
            let Some(ident) = &field.ident else {
                continue;
            };
            let mut wire = ident.unraw().to_string();
            for attribute in &field.attrs {
                if attribute.path().is_ident("serde") {
                    let _ = attribute.parse_nested_meta(|meta| {
                        if meta.path.is_ident("rename") {
                            wire = meta.value()?.parse::<syn::LitStr>()?.value();
                        } else if meta.input.peek(syn::Token![=]) {
                            meta.value()?.parse::<syn::Expr>()?;
                        }
                        Ok(())
                    });
                }
            }
            if !properties.remove(&wire) {
                continue;
            }
            let nullable = matches!(
                &field.ty,
                syn::Type::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == "Option")
            );
            field.attrs.retain_mut(|attribute| {
                if !attribute.path().is_ident("serde") {
                    return true;
                }
                let metas = attribute
                    .parse_args_with(
                        syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                    )
                    .expect("typify's serde attributes parse");
                let kept: syn::punctuated::Punctuated<syn::Meta, syn::Token![,]> = metas
                    .into_iter()
                    .filter(|meta| !meta.path().is_ident("deserialize_with"))
                    .collect();
                *attribute = syn::parse_quote!(#[serde(#kept)]);
                !kept.is_empty()
            });
            let ty = &field.ty;
            field.ty = syn::parse_quote!(::std::option::Option<#ty>);
            field.attrs.push(syn::parse_quote!(
                #[doc = " `None` from a deployment older than it (`baseline.json`)."]
            ));
            field.attrs.push(if nullable {
                syn::parse_quote!(#[serde(
                    default,
                    deserialize_with = "::aspen_wire::double_option",
                    skip_serializing_if = "::std::option::Option::is_none"
                )])
            } else {
                syn::parse_quote!(#[serde(
                    default,
                    skip_serializing_if = "::std::option::Option::is_none"
                )])
            });
        }
        if properties.is_empty() {
            self.0.remove(&name);
        }
    }
}

/// The properties `null` clears, by the schema of each `PATCH` body this crate generates (those
/// `aspen_wire` defines are `message_gen`'s, which already tell the three states apart), each as
/// typify names its field. A property is cleared by `null` when it is optional and its schema
/// admits `null`: the server's `#[merge_patch]` writes exactly those as `Option<Option<T>>`.
fn cleared_fields(
    document: &Value,
    replaced: &BTreeMap<String, String>,
) -> BTreeMap<String, BTreeSet<String>> {
    let schemas = &document["components"]["schemas"];
    let mut cleared = BTreeMap::new();
    for item in document["paths"]
        .as_object()
        .into_iter()
        .flat_map(|paths| paths.values())
    {
        let Some(reference) = item
            .pointer("/patch/requestBody/content/application~1json/schema/$ref")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let name = reference.trim_start_matches("#/components/schemas/");
        if replaced.contains_key(name) {
            continue;
        }
        let schema = &schemas[name];
        let required: BTreeSet<&str> = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let fields: BTreeSet<String> = schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(property, value)| !required.contains(property.as_str()) && admits_null(value))
            .map(|(property, _)| property.to_snake_case())
            .collect();
        if !fields.is_empty() {
            cleared.insert(type_name(name), fields);
        }
    }
    cleared
}

/// Whether a property's schema admits `null`: `type: [T, "null"]`, or a `oneOf` or `anyOf` with a
/// `null` option, as utoipa writes an optional reference.
fn admits_null(schema: &Value) -> bool {
    let is_null = |option: &Value| option.get("type").and_then(Value::as_str) == Some("null");
    schema["type"]
        .as_array()
        .is_some_and(|types| types.iter().any(|t| t.as_str() == Some("null")))
        || ["oneOf", "anyOf"]
            .iter()
            .filter_map(|key| schema[*key].as_array())
            .flatten()
            .any(is_null)
}

/// Gives each field `null` clears (`cleared_fields`) its third state: typify writes it as an
/// `Option<T>` that is left out when `None`, which cannot say "cleared", so it becomes an
/// `Option<Option<T>>` whose `Some(None)` is written as `null` and read back by
/// `aspen_wire::double_option`. Each field it changes is taken from the map, so what is left
/// names a property typify wrote no field for.
struct MergePatches(BTreeMap<String, BTreeSet<String>>);

impl syn::visit_mut::VisitMut for MergePatches {
    fn visit_item_struct_mut(&mut self, item: &mut syn::ItemStruct) {
        let name = item.ident.to_string();
        let Some(fields) = self.0.get_mut(&name) else {
            return;
        };
        for field in &mut item.fields {
            let Some(ident) = &field.ident else {
                continue;
            };
            if !fields.remove(&ident.to_string()) {
                continue;
            }
            let is_option = matches!(
                &field.ty,
                syn::Type::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == "Option")
            );
            assert!(is_option, "typify wrote {name}.{ident} as no Option");
            let ty = &field.ty;
            field.ty = syn::parse_quote!(::std::option::Option<#ty>);
            field.attrs.push(syn::parse_quote!(
                #[serde(default, deserialize_with = "::aspen_wire::double_option")]
            ));
        }
        if fields.is_empty() {
            self.0.remove(&name);
        }
    }
}

/// The Rust type a parameter's or body's schema names.
fn type_of(schema: &Value, schemas: &serde_json::Map<String, Value>) -> TokenStream {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.trim_start_matches("#/components/schemas/");
        assert!(schemas.contains_key(name), "{name} is not a component");
        let ident = format_ident!("{}", type_name(name));
        return quote!(#ident);
    }
    if let Some(one_of) = schema.get("oneOf").and_then(Value::as_array) {
        // `T | null`, as utoipa writes an optional reference.
        let non_null: Vec<&Value> = one_of
            .iter()
            .filter(|s| s.get("type").and_then(Value::as_str) != Some("null"))
            .collect();
        if non_null.len() == 1 {
            let inner = type_of(non_null[0], schemas);
            return quote!(::std::option::Option<#inner>);
        }
    }
    let ty = match schema.get("type") {
        Some(Value::Array(types)) => {
            let non_null: Vec<&str> = types
                .iter()
                .filter_map(Value::as_str)
                .filter(|t| *t != "null")
                .collect();
            let mut inner = schema.clone();
            inner["type"] = Value::String(non_null[0].to_owned());
            let inner = type_of(&inner, schemas);
            return quote!(::std::option::Option<#inner>);
        }
        Some(Value::String(t)) => t.as_str(),
        _ => return quote!(::serde_json::Value),
    };
    match ty {
        "string" => match schema.get("format").and_then(Value::as_str) {
            Some("uuid") => quote!(::uuid::Uuid),
            Some("date-time") => quote!(::chrono::DateTime<::chrono::Utc>),
            _ => quote!(::std::string::String),
        },
        "integer" => match schema.get("format").and_then(Value::as_str) {
            Some("int32") => quote!(i32),
            Some("uint32") => quote!(u32),
            Some("uint64") => quote!(u64),
            Some("uint8") => quote!(u8),
            Some("uint16") => quote!(u16),
            _ => quote!(i64),
        },
        "number" => quote!(f64),
        "boolean" => quote!(bool),
        "array" => {
            let inner = type_of(&schema["items"], schemas);
            quote!(::std::vec::Vec<#inner>)
        }
        _ => quote!(::serde_json::Value),
    }
}

/// Typify's name for a component: its own, made a Rust type name where it is not one already
/// (`Page_User` is `PageUser`).
fn type_name(name: &str) -> String {
    if name.chars().all(|c| c.is_ascii_alphanumeric()) {
        name.to_owned()
    } else {
        name.to_upper_camel_case()
    }
}

fn generate_operations(document: &Value, schemas: &serde_json::Map<String, Value>) -> TokenStream {
    let mut out = TokenStream::new();
    let paths = document["paths"]
        .as_object()
        .expect("openapi.yaml has paths");
    for (path, item) in paths {
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(operation) = item.get(method) else {
                continue;
            };
            out.extend(operation_fn(path, method, operation, schemas));
        }
    }
    out
}

fn operation_fn(
    path: &str,
    method: &str,
    operation: &Value,
    schemas: &serde_json::Map<String, Value>,
) -> TokenStream {
    let id = operation["operationId"]
        .as_str()
        .unwrap_or_else(|| panic!("{method} {path} has no operationId"));
    let fn_name = format_ident!("{}", id.to_snake_case());
    let method_ident = format_ident!("{}", method.to_upper_camel_case());
    let doc = operation
        .get("summary")
        .and_then(Value::as_str)
        .map(|s| format!(" `{} {path}`: {s}", method.to_uppercase()))
        .unwrap_or_else(|| format!(" `{} {path}`", method.to_uppercase()));

    let parameters = operation
        .get("parameters")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut path_args = Vec::new();
    let mut path_fills = Vec::new();
    let mut query_fields = Vec::new();
    let mut query_pushes = Vec::new();
    let mut header_fields = Vec::new();
    let mut header_pushes = Vec::new();
    let mut asks_device = false;
    for parameter in &parameters {
        let name = parameter["name"].as_str().unwrap();
        let field = rust_field(name);
        let required = parameter.get("required").and_then(Value::as_bool) == Some(true);
        let ty = type_of(&parameter["schema"], schemas);
        let field_doc = parameter
            .get("description")
            .and_then(Value::as_str)
            .map(|d| format!(" {d}"))
            .unwrap_or_default();
        match parameter["in"].as_str().unwrap() {
            "path" => {
                path_args.push(quote!(#field: &#ty));
                let placeholder = format!("{{{name}}}");
                path_fills.push(quote!(
                    let path = path.replace(#placeholder, &crate::path_segment(#field));
                ));
            }
            "query" => {
                let is_array =
                    parameter["schema"].get("type").and_then(Value::as_str) == Some("array");
                let push = if is_array {
                    // `style: form, explode: false`: one parameter, comma separated.
                    quote!(if let Some(values) = &self.#field {
                        query.push((#name, crate::comma_separated(values)));
                    })
                } else if required {
                    quote!(query.push((#name, crate::query_value(&self.#field)));)
                } else {
                    quote!(if let Some(value) = &self.#field {
                        query.push((#name, crate::query_value(value)));
                    })
                };
                query_pushes.push(push);
                if required && !is_array {
                    query_fields.push(quote!(#[doc = #field_doc] pub #field: #ty));
                } else {
                    query_fields
                        .push(quote!(#[doc = #field_doc] pub #field: ::std::option::Option<#ty>));
                }
            }
            "header" => {
                // HTTP's field names are matched without regard to case.
                asks_device |= name.eq_ignore_ascii_case("aspen-device");
                header_fields.push(quote!(#[doc = #field_doc] pub #field: ::std::option::Option<::std::string::String>));
                header_pushes.push(quote!(if let Some(value) = &self.#field {
                    headers.push((#name, value.clone()));
                }));
            }
            other => panic!("{method} {path}: parameter in {other}"),
        }
    }

    let struct_base = id.to_upper_camel_case();
    let mut definitions = TokenStream::new();
    let mut args = path_args.clone();
    let mut query_build = quote!(let query: ::std::vec::Vec<(&'static str, ::std::string::String)> = ::std::vec::Vec::new(););
    if !query_fields.is_empty() {
        let query_ident = format_ident!("{struct_base}Query");
        let query_doc = format!(" The query of `{id}`.");
        definitions.extend(quote! {
            #[doc = #query_doc]
            #[derive(Debug, Clone, Default)]
            pub struct #query_ident { #(#query_fields),* }
            impl #query_ident {
                fn pairs(&self) -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                    let mut query = ::std::vec::Vec::new();
                    #(#query_pushes)*
                    query
                }
            }
        });
        args.push(quote!(query: &#query_ident));
        query_build = quote!(let query = query.pairs(););
    }
    let mut header_build = quote!(let headers: ::std::vec::Vec<(&'static str, ::std::string::String)> = ::std::vec::Vec::new(););
    if !header_fields.is_empty() {
        let headers_ident = format_ident!("{struct_base}Headers");
        let headers_doc = format!(" The headers `{id}` takes.");
        definitions.extend(quote! {
            #[doc = #headers_doc]
            #[derive(Debug, Clone, Default)]
            pub struct #headers_ident { #(#header_fields),* }
            impl #headers_ident {
                fn pairs(&self) -> ::std::vec::Vec<(&'static str, ::std::string::String)> {
                    let mut headers = ::std::vec::Vec::new();
                    #(#header_pushes)*
                    headers
                }
            }
        });
        args.push(quote!(headers: &#headers_ident));
        header_build = quote!(let headers = headers.pairs(););
    }

    let mut body_build = quote!(let body = ::std::option::Option::None;);
    if let Some(body) = operation.get("requestBody") {
        let schema = &body["content"]["application/json"]["schema"];
        assert!(!schema.is_null(), "{method} {path}: body is not JSON");
        let ty = type_of(schema, schemas);
        args.push(quote!(body: &#ty));
        body_build = quote!(let body = ::std::option::Option::Some(::serde_json::to_value(body).expect("a request body serializes")););
    }

    // What a success answers: the JSON of each 2xx that has one.
    let responses = operation["responses"].as_object().unwrap();
    let mut answers: Vec<(u16, Option<TokenStream>)> = Vec::new();
    for (status, response) in responses {
        let Ok(code) = status.parse::<u16>() else {
            continue;
        };
        if !(200..300).contains(&code) {
            continue;
        }
        let schema = response
            .get("content")
            .and_then(|c| c.get("application/json"))
            .map(|c| &c["schema"]);
        answers.push((code, schema.map(|s| type_of(s, schemas))));
    }
    let distinct: BTreeSet<String> = answers
        .iter()
        .filter_map(|(_, t)| t.as_ref().map(ToString::to_string))
        .collect();
    let (answer, decode) = match distinct.len() {
        0 => (
            quote!(()),
            quote!(|_status, _body| ::std::result::Result::Ok(())),
        ),
        1 => {
            let ty = answers.iter().find_map(|(_, t)| t.clone()).unwrap();
            let empty: Vec<u16> = answers
                .iter()
                .filter(|(_, t)| t.is_none())
                .map(|(c, _)| *c)
                .collect();
            assert!(
                empty.is_empty(),
                "{method} {path}: answers with and without a body"
            );
            (ty, quote!(|_status, body| ::serde_json::from_slice(body)))
        }
        _ => {
            // Several statuses answering different records: an enum, by status.
            let answer_ident = format_ident!("{struct_base}Answer");
            let answer_doc = format!(" What `{id}` answers, by status.");
            let variants: Vec<TokenStream> = answers
                .iter()
                .map(|(code, ty)| {
                    let variant = format_ident!("Status{code}");
                    match ty {
                        Some(ty) => quote!(#variant(#ty)),
                        None => quote!(#variant),
                    }
                })
                .collect();
            let arms: Vec<TokenStream> = answers
                .iter()
                .map(|(code, ty)| {
                    let variant = format_ident!("Status{code}");
                    match ty {
                        Some(_) => quote!(#code => ::serde_json::from_slice(body).map(#answer_ident::#variant)),
                        None => quote!(#code => ::std::result::Result::Ok(#answer_ident::#variant)),
                    }
                })
                .collect();
            definitions.extend(quote! {
                #[doc = #answer_doc]
                #[derive(Debug, Clone)]
                pub enum #answer_ident { #(#variants),* }
            });
            (
                quote!(#answer_ident),
                quote!(|status, body| match status {
                    #(#arms,)*
                    _ => ::std::result::Result::Err(<::serde_json::Error as ::serde::de::Error>::custom("a success status the operation does not declare")),
                }),
            )
        }
    };
    let path_lit = path.to_owned();
    let device = asks_device.then(|| quote!(.asking_device()));

    quote! {
        #definitions
        #[doc = #doc]
        pub fn #fn_name(#(#args),*) -> crate::Call<#answer> {
            let path = ::std::string::String::from(#path_lit);
            #(#path_fills)*
            #query_build
            #header_build
            #body_build
            crate::Call::new(crate::Method::#method_ident, #id, path, query, headers, body, #decode)#device
        }
    }
}

fn rust_field(name: &str) -> syn::Ident {
    let snake = name.replace(['[', ']', '-'], "_").to_snake_case();
    match snake.as_str() {
        "type" | "match" | "ref" | "move" | "in" | "as" | "fn" | "mod" | "use" | "where"
        | "loop" => syn::Ident::new_raw(&snake, proc_macro2::Span::call_site()),
        _ => format_ident!("{snake}"),
    }
}
