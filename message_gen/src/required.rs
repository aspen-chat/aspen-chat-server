//! Which fields of a type the server sends are required in its schemas, decided from their serde
//! attributes. utoipa and schemars (under its default, deserializing, contract) take every
//! `Option` field to be optional; a field the server always writes, `null` or a value, is
//! required and nullable instead, so a reader's types say "always present, maybe null", and
//! absence keeps a meaning of its own: left out by `skip_serializing_if`, or by a deployment that
//! predates a field marked `default`.

use quote::quote;
use syn::parse::Parser;
use syn::{Attribute, Fields, Item, Meta, Token, Type, punctuated::Punctuated};

/// Which schema derives a type has, so only their own helper attributes are added.
#[derive(Clone, Copy)]
pub(crate) struct Derives {
    pub(crate) utoipa: bool,
    pub(crate) schemars: bool,
}

impl Derives {
    pub(crate) fn of(attrs: &[Attribute]) -> Self {
        let mut derives = Derives {
            utoipa: false,
            schemars: false,
        };
        for attr in attrs.iter().filter(|a| a.path().is_ident("derive")) {
            let Ok(paths) =
                attr.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
            else {
                continue;
            };
            for path in paths {
                match path.segments.last().map(|s| s.ident.to_string()).as_deref() {
                    Some("ToSchema") => derives.utoipa = true,
                    Some("JsonSchema") => derives.schemars = true,
                    _ => {}
                }
            }
        }
        derives
    }

    /// The attributes that make a field required in each schema the type derives. schemars'
    /// own `required` would also drop `null` from the field's schema (it means "must be
    /// `Some`"), so the field is marked with [`MARK`] instead, which [`collect_marked`]'s
    /// transform on the type turns into an entry of `required`.
    pub(crate) fn required_attributes(self) -> Vec<Attribute> {
        let utoipa = self.utoipa.then(|| quote!(#[schema(required = true)]));
        let schemars = self
            .schemars
            .then(|| quote!(#[schemars(extend(#MARK = true))]));
        Attribute::parse_outer
            .parse2(quote!(#utoipa #schemars))
            .expect("the attributes are written above")
    }
}

/// The key a field's JSON Schema carries, until its type's transform takes it away, to say the
/// field is required.
const MARK: &str = "x-aspen-required";

/// The type attribute that, in its JSON Schema and every schema within it (an enum's variants),
/// adds each property marked with [`MARK`] to `required` and takes the mark away. Harmless on a
/// type with no marked field.
pub(crate) fn collect_marked() -> Attribute {
    let mut attrs = Attribute::parse_outer
        .parse2(quote! {
            #[schemars(transform = ::schemars::transform::RecursiveTransform(
                |schema: &mut ::schemars::Schema| {
                    let ::std::option::Option::Some(object) = schema.as_object_mut() else {
                        return;
                    };
                    let marked: ::std::vec::Vec<::std::string::String> = match object
                        .get_mut("properties")
                        .and_then(|properties| properties.as_object_mut())
                    {
                        ::std::option::Option::Some(properties) => properties
                            .iter_mut()
                            .filter_map(|(name, property)| {
                                property.as_object_mut()?.remove(#MARK).map(|_| name.clone())
                            })
                            .collect(),
                        ::std::option::Option::None => return,
                    };
                    if marked.is_empty() {
                        return;
                    }
                    let required = object
                        .entry("required")
                        .or_insert_with(|| ::std::vec::Vec::<::std::string::String>::new().into());
                    if let ::std::option::Option::Some(required) = required.as_array_mut() {
                        for name in marked {
                            if !required.iter().any(|r| r.as_str() == ::std::option::Option::Some(name.as_str())) {
                                required.push(name.into());
                            }
                        }
                    }
                }
            ))]
        })
        .expect("the attribute is written above");
    attrs.pop().expect("one attribute")
}

/// Whether a field of type `ty` with `attrs` is an `Option` the server always writes: no
/// `skip_serializing_if` or `skip` leaves it out, no `default` (on it, or `container_default`
/// on its type) says a sender may, and its schema attributes do not already say whether it is
/// required.
pub(crate) fn always_written_option(
    attrs: &[Attribute],
    ty: &Type,
    container_default: bool,
) -> bool {
    is_option(ty)
        && !container_default
        && !attrs.iter().any(|attr| {
            (attr.path().is_ident("serde")
                && names_any(
                    attr,
                    &[
                        "skip_serializing_if",
                        "skip_serializing",
                        "skip",
                        "default",
                        "flatten",
                    ],
                ))
                || ((attr.path().is_ident("schema") || attr.path().is_ident("schemars"))
                    && names_any(attr, &["required"]))
        })
}

/// Whether a type's own `#[serde(default)]` lets every field be left out.
pub(crate) fn container_default(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("serde") && names_any(attr, &["default"]))
}

/// Whether one of `names` is a parameter of `attr`'s list (`#[serde(default, rename = "x")]`).
fn names_any(attr: &Attribute, names: &[&str]) -> bool {
    let Ok(metas) = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else {
        return false;
    };
    metas
        .iter()
        .any(|meta| names.iter().any(|name| meta.path().is_ident(name)))
}

/// Syntactic check for `Option<...>`. The macro only sees tokens, so a type alias hiding an
/// `Option` is not detected; the types it is used on spell `Option` out.
pub(crate) fn is_option(ty: &Type) -> bool {
    match ty {
        Type::Path(p) => p
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Option"),
        _ => false,
    }
}

/// `#[sent]`'s work: every named field of the struct, or of each of the enum's variants, that
/// is an `Option` the server always writes gets the attributes that make it required.
pub(crate) fn mark_sent(item: &mut Item) -> Result<(), (proc_macro2::Span, &'static str)> {
    let (attrs, fields): (&mut Vec<Attribute>, Vec<&mut Fields>) = match item {
        Item::Struct(s) => (&mut s.attrs, vec![&mut s.fields]),
        Item::Enum(e) => (
            &mut e.attrs,
            e.variants.iter_mut().map(|v| &mut v.fields).collect(),
        ),
        _ => {
            return Err((
                proc_macro2::Span::call_site(),
                "sent goes on a struct or an enum the server sends",
            ));
        }
    };
    let derives = Derives::of(attrs);
    if !derives.utoipa && !derives.schemars {
        return Err((
            proc_macro2::Span::call_site(),
            "sent marks fields for the schemas a type derives, and this one derives neither \
            ToSchema nor JsonSchema; put #[sent] above its #[derive(...)]",
        ));
    }
    let container_default = container_default(attrs);
    for fields in fields {
        for field in fields.iter_mut().filter(|field| field.ident.is_some()) {
            if always_written_option(&field.attrs, &field.ty, container_default) {
                field.attrs.extend(derives.required_attributes());
            }
        }
    }
    if derives.schemars {
        attrs.push(collect_marked());
    }
    Ok(())
}
