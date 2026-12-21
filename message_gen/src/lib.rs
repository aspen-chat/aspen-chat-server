use proc_macro_error::{abort, proc_macro_error};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Attribute, Field, Fields, FieldsNamed, Ident, ItemEnum, LitStr, Meta, MetaList, Token, Type,
    meta::ParseNestedMeta, parse::Parse, parse_macro_input, parse_quote, spanned::Spanned,
};

extern crate proc_macro;

mod required;

use required::{Derives, always_written_option, is_option};

/// Based on this enum we are going to generate multiple types, none of which are the input enum.
///
/// Record structs, one per variant. These are the wire representation of an entity and appear in
/// REST responses and in `Create` server events.
///
/// `*CreateRequest` / `*UpdateRequest`, the JSON request bodies accepted by the REST API. Every
/// identifier travels in the URL path (or is derived from the session), so request bodies only
/// carry the fields a client is allowed to set.
///
/// `ServerEvent`, these describe to the client actions taken by other clients (or maybe the server)
///
/// The purpose of this macro is to keep the request and `ServerEvent` types in sync, as well as
/// reduce the toil surrounding managing several parallel type definitions for every record.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn message_enum_source(
    _attr: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    let en: ItemEnum = parse_macro_input!(input);
    let mut request_structs = Vec::new();
    let mut event_variants = Vec::new();
    let mut event_variant_types = Vec::new();
    let mut record_types = Vec::new();
    // Every record and request generated, named as its schema is, for `schemas()`.
    let mut generated = Vec::new();
    // The requests among them, for `request::names()`.
    let mut requests = Vec::new();
    for variant in en.variants {
        let entity = Entity::parse(&variant.attrs);
        if entity.custom_event {
            let mut event_variant = variant.clone();
            let new_attrs = not_our_attrs(event_variant.attrs.iter());
            event_variant.attrs = new_attrs.cloned().collect();
            // `ServerEvent` derives JsonSchema alone.
            let derives = Derives {
                utoipa: false,
                schemars: true,
            };
            for field in event_variant.fields.iter_mut() {
                if always_written_option(&field.attrs, &field.ty, false) {
                    field.attrs.extend(derives.required_attributes());
                }
            }
            event_variants.push(event_variant.into_token_stream());
            continue;
        }
        let Fields::Named(fields) = variant.fields else {
            abort!(
                variant.ident.span(),
                "expected all enum variants to use named fields, {} does not use named fields",
                variant.ident
            );
        };
        let specs = field_specs(fields, &entity);
        let of = |wanted: fn(Kind) -> bool| {
            specs
                .iter()
                .filter(|spec| wanted(spec.kind))
                .collect::<Vec<_>>()
        };
        // At least one id field is mandatory, for some records like `react` and `community_user`, all fields could be id fields.
        let id_fields = of(|kind| kind == Kind::Id);
        let parent_fields = of(|kind| kind == Kind::Parent);
        let client_fields = of(|kind| kind == Kind::Client);
        let updatable_fields = of(|kind| kind == Kind::Updatable);
        // Every field an update request carries: those its event carries too, and the secrets it
        // replaces, which no event carries.
        let patched_fields = client_fields
            .iter()
            .chain(&updatable_fields)
            .copied()
            .collect::<Vec<_>>();
        let replaced_secrets = of(|kind| kind == Kind::Secret { updatable: true });
        let permanent_fields = of(|kind| matches!(kind, Kind::Permanent { .. }));
        let server_fields = of(|kind| matches!(kind, Kind::Server { .. }));
        // Accepted on create but kept out of records and events: secrets, and inputs the server
        // transforms rather than stores.
        let secret_fields = of(|kind| matches!(kind, Kind::Secret { .. }));
        // Fields the server may change after creation besides those clients change; carried by
        // update events so clients can follow them.
        let server_mutable_fields = of(|kind| {
            matches!(
                kind,
                Kind::Permanent {
                    server_mutable: true
                } | Kind::Server { mutable: true }
            )
        });
        if id_fields.is_empty() && entity.commands {
            abort!(
                variant.ident.span(),
                "no id field found, at least one field in each variant must be annotated with #[message_gen(id)]"
            )
        }

        // TODO: Can we annotate/gather the id fields for parent records to be sent in server events? This might make
        // updating client UI easier. It can probably be managed without, though the client would likely need to retain
        // an omni-list of every ID currently in its memory to do an efficient lookup.
        let id_fields_all = id_fields
            .iter()
            .map(|spec| spec.field.clone())
            .collect::<Vec<_>>();
        let variant_ident = &variant.ident.clone();
        // Requests take fields they do not know, since clients newer than this deployment send
        // them; a client checks a capability before sending what an older one may not know.
        let request_serde = quote!(#[serde(rename_all = "camelCase")]);
        // Create request: everything the client may set at creation time. Identifiers and parent
        // references arrive via the URL path, server authoritative fields are never accepted.
        if entity.commands
            && entity.create
            && (!client_fields.is_empty()
                || !permanent_fields.is_empty()
                || !secret_fields.is_empty())
        {
            let create_request_ident = format_ident!("{}CreateRequest", variant.ident);
            generated.push(quote!(request::#create_request_ident));
            requests.push(create_request_ident.clone());
            let fields = client_fields
                .iter()
                .chain(&permanent_fields)
                .chain(&secret_fields)
                .map(|spec| spec.declare(Surface::CreateRequest));
            // Serialize, so a request that must wait (a poll waiting for its channel's mana)
            // is kept as it came.
            request_structs.push(quote! {
                #[derive(::serde::Deserialize, ::serde::Serialize, ::utoipa::ToSchema, Clone)]
                #request_serde
                pub struct #create_request_ident {
                    #(#fields,)*
                }
            });
        }
        let mut event_sub_variants = Vec::new();
        // The fields an `Update` event carries, when the entity has one.
        let mut updated_fields = Vec::new();
        if entity.events {
            // With `create_included`, the event carries related records beside the record, as a
            // REST read sideloads them, so a reader needs no read of its own to show it.
            let created = match &entity.create_included {
                Some(included) => {
                    quote!(::aspen_wire::Created<super::#variant_ident, super::#included>)
                }
                None => quote!(super::#variant_ident),
            };
            event_sub_variants.push(quote! {
                #[serde(rename_all = "camelCase")]
                Create(#created)
            });
        }

        // Update request and update event. Both use JSON Merge Patch semantics: a field that is
        // absent is left unchanged, a field that is present (including an explicit `null` for
        // nullable fields) is written. Skip both when the variant has no updatable fields.
        if !patched_fields.is_empty()
            || !server_mutable_fields.is_empty()
            || !replaced_secrets.is_empty()
        {
            if entity.commands && !(patched_fields.is_empty() && replaced_secrets.is_empty()) {
                let update_request_ident = format_ident!("{}UpdateRequest", variant.ident);
                generated.push(quote!(request::#update_request_ident));
                requests.push(update_request_ident.clone());
                let fields = patched_fields.iter().chain(&replaced_secrets).map(|spec| {
                    patch_field(
                        &spec.field.attrs,
                        &parse_quote!(pub),
                        spec.ident(),
                        &spec.field.ty,
                    )
                });
                // Every field is optional, so the default is a patch that changes nothing.
                // Serialize, for a client of the API written in Rust (the GPUI client).
                request_structs.push(quote! {
                    #[derive(::serde::Deserialize, ::serde::Serialize, ::utoipa::ToSchema, Default, Clone)]
                    #request_serde
                    pub struct #update_request_ident {
                        #(#fields,)*
                    }

                    impl ::aspen_wire::MergePatch for #update_request_ident {}
                });
            }
            if entity.events && !(patched_fields.is_empty() && server_mutable_fields.is_empty()) {
                let changed = patched_fields
                    .iter()
                    .chain(&server_mutable_fields)
                    .map(|spec| {
                        let attrs = &spec.field.attrs;
                        let ident = spec.ident();
                        let ty = &spec.field.ty;
                        // A nullable field's `null` is a change to it, which an absent one is not.
                        let read = is_option(ty).then(|| {
                            quote!(#[serde(default, deserialize_with = "::aspen_wire::double_option")])
                        });
                        quote! {
                            #(#attrs)*
                            #[serde(skip_serializing_if = "Option::is_none")]
                            #read
                            #ident: Option<#ty>
                        }
                    });
                updated_fields = patched_fields
                    .iter()
                    .chain(&server_mutable_fields)
                    .map(|spec| spec.ident().clone())
                    .collect();
                event_sub_variants.push(quote! {
                    #[serde(rename_all = "camelCase")]
                    Update {
                        #(#id_fields_all,)*
                        #(#changed,)*
                    }
                })
            }
        }
        if entity.events {
            event_sub_variants.push(quote! {
                #[serde(rename_all = "camelCase")]
                Delete {
                    #(#id_fields_all,)*
                }
            });
            let event_variant_ident = format_ident!("{}Event", variant.ident);
            event_variants.push(quote! {
                #variant_ident(#event_variant_ident)
            });
            // A client holding the record applies the stream's updates through `merge`, so the
            // fields an update writes are named here alone.
            let merge = (!updated_fields.is_empty()).then(|| {
                quote! {
                    impl super::#variant_ident {
                        /// Writes `event`'s fields onto the record when it is an `Update`, as a
                        /// JSON Merge Patch: each field it carries is written, a nullable field's
                        /// `null` included, and the rest are left as they are. `Create` and
                        /// `Delete` change nothing here.
                        pub fn merge(&mut self, event: #event_variant_ident) {
                            if let #event_variant_ident::Update { #(#updated_fields,)* .. } = event {
                                #(
                                    if let ::std::option::Option::Some(value) = #updated_fields {
                                        self.#updated_fields = value;
                                    }
                                )*
                            }
                        }
                    }
                }
            });
            event_variant_types.push(quote! {
                #[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize, ::schemars::JsonSchema)]
                #[serde(rename_all = "camelCase")]
                #[serde(tag = "type")]
                pub enum #event_variant_ident {
                    #(#event_sub_variants,)*
                }

                #merge
            });
        }
        generated.push(quote!(#variant_ident));
        // The variant's own attributes, its `///` docs, describe the record.
        let variant_docs = not_our_attrs(variant.attrs.iter());
        let record_fields = id_fields
            .iter()
            .chain(&parent_fields)
            .chain(&server_fields)
            .chain(&client_fields)
            .chain(&permanent_fields)
            .chain(&updatable_fields)
            .map(|spec| spec.declare(Surface::Record));
        let collect_marked = required::collect_marked();
        // Structure definition for use in associations (pub fields so app layer can construct these)
        record_types.push(quote! {
            #(#variant_docs)*
            #[derive(
                Debug,
                Clone,
                ::serde::Serialize,
                ::serde::Deserialize,
                ::utoipa::ToSchema,
                ::schemars::JsonSchema,
            )]
            #[serde(rename_all = "camelCase")]
            #collect_marked
            pub struct #variant_ident {
                #(#record_fields,)*
            }
        });
    }
    let server_event_collect_marked = required::collect_marked();
    quote! {
        #(#record_types)*

        /// The OpenAPI schema of every record and request generated here, by name, which the
        /// snapshot test of `aspen_wire` holds, so a change to the macro shows in what it makes.
        pub fn schemas() -> ::std::vec::Vec<(
            ::std::string::String,
            ::utoipa::openapi::RefOr<::utoipa::openapi::schema::Schema>,
        )> {
            ::std::vec![#((
                <#generated as ::utoipa::ToSchema>::name().into_owned(),
                <#generated as ::utoipa::PartialSchema>::schema(),
            )),*]
        }

        pub mod request {
            use super::*;
            #(#request_structs)*

            /// The schema name of every request body generated here, which `api::hand_written`'s
            /// test tells from the bodies written by hand.
            pub fn names() -> ::std::vec::Vec<::std::string::String> {
                ::std::vec![#(<#requests as ::utoipa::ToSchema>::name().into_owned()),*]
            }
        }

        pub mod server_event {
            use super::*;

            #(#event_variant_types)*

            #[derive(
                Debug,
                Clone,
                ::serde::Serialize,
                ::serde::Deserialize,
                ::schemars::JsonSchema,
                ::strum::EnumDiscriminants,
            )]
            #[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
            #[serde(tag = "serverEvent")]
            // Each event's kind, named as its `serverEvent` tag, which a reader can match on
            // with no wildcard before decoding the event itself.
            #[strum_discriminants(
                name(ServerEventKind),
                derive(Hash, ::strum::VariantArray, ::strum::IntoStaticStr, ::strum::EnumString),
                strum(serialize_all = "camelCase")
            )]
            #server_event_collect_marked
            pub enum ServerEvent {
                #(#event_variants),*
            }
        }
    }
    .into_token_stream()
    .into()
}

/// What a variant's own `message_gen` attribute asks of the entity as a whole.
struct Entity {
    /// Whether `Create`, `Update`, and `Delete` events are generated.
    events: bool,
    /// Whether request structs are generated at all.
    commands: bool,
    /// Whether the create request is generated, when requests are.
    create: bool,
    custom_event: bool,
    /// The type of what the `Create` event carries beside the record (`create_included`).
    create_included: Option<Type>,
}

impl Entity {
    fn parse(attrs: &[Attribute]) -> Self {
        let mut no_events = None;
        let mut no_commands = None;
        let mut no_create = None;
        let mut custom_event = None;
        let mut create_included: Option<(proc_macro2::Span, Type)> = None;
        for attr in our_attrs(attrs.iter()) {
            parse_parameters(attr, |meta, ident| {
                if ident == "create_included" {
                    let refusal = "create_included names the type its Create event carries \
                        beside the record, as text: create_included = \"MessageIncluded\"";
                    let Some(text) = value_of(meta, refusal) else {
                        abort!(ident.span(), "{}", refusal);
                    };
                    let ty = text
                        .parse::<Type>()
                        .unwrap_or_else(|_| abort!(text.span(), "{}", refusal));
                    create_included = Some((meta.path.span(), ty));
                    return;
                }
                let slot = match ident.to_string().as_str() {
                    "no_events" => &mut no_events,
                    "no_commands" => &mut no_commands,
                    "no_create" => &mut no_create,
                    "custom_event" => &mut custom_event,
                    _ => abort!(
                        ident.span(),
                        "unrecognized message_gen parameter `{}`",
                        ident
                    ),
                };
                *slot = Some(meta.path.span());
            });
        }
        if let (Some(span), Some(_)) = (no_create, no_commands) {
            abort!(
                span,
                "no_commands already leaves out every request; no_create leaves out the create \
                request alone and keeps the update request"
            );
        }
        if let Some(span) = custom_event
            && (no_events.is_some() || no_commands.is_some() || no_create.is_some())
        {
            abort!(
                span,
                "a custom_event is one server event, with no record, requests, or events of its \
                own, so it takes no other entity-level parameter"
            );
        }
        if let Some((span, _)) = &create_included
            && (no_events.is_some() || custom_event.is_some())
        {
            abort!(
                *span,
                "create_included is what an entity's Create event carries, and with no_events or \
                custom_event it has none"
            );
        }
        Entity {
            create_included: create_included.map(|(_, ty)| ty),
            events: no_events.is_none() && custom_event.is_none(),
            commands: no_commands.is_none() && custom_event.is_none(),
            create: no_create.is_none(),
            custom_event: custom_event.is_some(),
        }
    }
}

/// Who sets a field, and when it may change: which of the generated types carry it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Id,
    Parent,
    /// Set at creation and changed by update requests.
    Client,
    /// Set at creation and never by clients after; `server_mutable` when the server may still
    /// change it, so update events carry it.
    Permanent {
        server_mutable: bool,
    },
    /// Set by the server alone; `mutable` when it may change after creation, so update events
    /// carry it.
    Server {
        mutable: bool,
    },
    /// Accepted on create, and never in a record or event; `updatable` when an update request
    /// may replace it too (a client secret rotated).
    Secret {
        updatable: bool,
    },
    /// Changed by update requests, and not set at creation.
    Updatable,
}

/// Whether a field may be absent, taking its type's default.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Defaulted {
    No,
    /// `default`: absent from a create request, or from a record of a deployment that predates
    /// the field, so a field added later refuses no request and breaks no reader of an older
    /// deployment's records. On a server-set field it concerns records alone.
    Always,
    /// `default = "create"`: absent from a create request alone, for a field every deployment's
    /// records have always carried.
    Create,
}

/// The generated types a field is declared on, with the serde attributes each needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Record,
    CreateRequest,
}

struct FieldSpec {
    /// The field with its `message_gen` attributes taken off.
    field: Field,
    kind: Kind,
    defaulted: Defaulted,
    /// The function a defaulted field's default comes from (`with`), when not its type's.
    with: Option<LitStr>,
    /// Attributes for the record alone (`record(...)`), beside those every surface takes.
    record_attrs: Vec<Attribute>,
}

impl FieldSpec {
    fn ident(&self) -> &Ident {
        self.field
            .ident
            .as_ref()
            .expect("named fields have identifiers")
    }

    /// The field as `surface` declares it: one that may be absent there takes its type's
    /// default when it is.
    fn declare(&self, surface: Surface) -> proc_macro2::TokenStream {
        let Field { attrs, ty, .. } = &self.field;
        let ident = self.ident();
        let defaulted = match self.defaulted {
            Defaulted::No => false,
            Defaulted::Always => true,
            Defaulted::Create => surface == Surface::CreateRequest,
        };
        let default = defaulted.then(|| match &self.with {
            Some(path) => quote!(#[serde(default = #path)]),
            None => quote!(#[serde(default)]),
        });
        let record_attrs = match surface {
            Surface::Record => self.record_attrs.as_slice(),
            Surface::CreateRequest => &[],
        };
        // A record's `Option` field is written `null` or a value, so its schemas require it,
        // unless `default` says a deployment that predates it leaves it out.
        let required = if surface == Surface::Record
            && !defaulted
            && always_written_option(&[attrs.as_slice(), record_attrs].concat(), ty, false)
        {
            Derives {
                utoipa: true,
                schemars: true,
            }
            .required_attributes()
        } else {
            Vec::new()
        };
        quote! {
            #(#attrs)*
            #(#record_attrs)*
            #(#required)*
            #default
            pub #ident: #ty
        }
    }
}

/// A JSON Merge Patch of something that is not an entity of `message_enum_source` (a settings
/// row, a view), with the rules its update requests follow. Each field is written as the value it
/// sets: `T` becomes an `Option<T>` that is absent or a value, never `null`, and `Option<T>` an
/// `Option<Option<T>>` in which `null` clears it. The struct derives `Deserialize`, `ToSchema`,
/// `Default` (a patch that changes nothing), and `Clone`, reads camelCase, and implements
/// `aspen_wire::MergePatch`. Like every request, it takes fields it does not know. A field's other
/// attributes stay on it.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn merge_patch(
    attr: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    if let Some(parameter) = proc_macro2::TokenStream::from(attr).into_iter().next() {
        abort!(parameter.span(), "merge_patch takes no parameters");
    }
    let item: syn::ItemStruct = parse_macro_input!(input);
    let Fields::Named(fields) = &item.fields else {
        abort!(
            item.ident.span(),
            "merge_patch needs a struct with named fields"
        );
    };
    if !item.generics.params.is_empty() {
        abort!(
            item.generics.span(),
            "merge_patch does not take generic parameters"
        );
    }
    let syn::ItemStruct {
        attrs, vis, ident, ..
    } = &item;
    let fields = fields.named.iter().map(|field| {
        let Some(name) = &field.ident else {
            unreachable!("named fields have names")
        };
        patch_field(&field.attrs, &field.vis, name, &field.ty)
    });
    quote! {
        #(#attrs)*
        #[derive(::serde::Deserialize, ::utoipa::ToSchema, Default, Clone)]
        #[serde(rename_all = "camelCase")]
        #vis struct #ident {
            #(#fields,)*
        }

        impl ::aspen_wire::MergePatch for #ident {}
    }
    .into()
}

/// A type the server sends (a response, a frame, a record held inside one): each `Option` field
/// it always writes, `null` or a value, is required and nullable in the schemas it derives
/// (`ToSchema`, `JsonSchema`), as its serde attributes decide. A field `skip_serializing_if` or
/// `skip` leaves out, or one `default` says a sender may leave out, stays optional, and so does
/// one whose `schema`/`schemars` attributes already say. Goes above the type's
/// `#[derive(...)]`, whose helper attributes it adds.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn sent(
    attr: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    if let Some(parameter) = proc_macro2::TokenStream::from(attr).into_iter().next() {
        abort!(parameter.span(), "sent takes no parameters");
    }
    let mut item: syn::Item = parse_macro_input!(input);
    if let Err((span, refusal)) = required::mark_sent(&mut item) {
        abort!(span, "{}", refusal);
    }
    item.into_token_stream().into()
}

/// One field of an update request: `Option<ty>`, absent when unchanged.
///
/// Serde collapses a JSON `null` into the *outer* `None` of an `Option<Option<T>>`, which would
/// make "clear this field" indistinguishable from "leave it alone". Nullable fields therefore
/// route through `double_option`, which maps a present `null` to `Some(None)`. Non-nullable
/// fields are wrapped in `Option` only to express "absent"; the schema must not advertise `null`
/// as an acceptable value for them.
fn patch_field(
    attrs: &[Attribute],
    vis: &syn::Visibility,
    ident: &Ident,
    ty: &Type,
) -> proc_macro2::TokenStream {
    // Absent when `None`, so a client serializing a patch writes only what it changes, and
    // `Some(None)` of a nullable field as the `null` that clears it.
    let serde = if is_option(ty) {
        quote!(#[serde(default, deserialize_with = "::aspen_wire::double_option", skip_serializing_if = "Option::is_none")])
    } else {
        quote!(#[serde(default, skip_serializing_if = "Option::is_none")] #[schema(nullable = false)])
    };
    quote! {
        #(#attrs)*
        #serde
        #vis #ident: Option<#ty>
    }
}

fn our_attrs<'a>(attrs: impl Iterator<Item = &'a Attribute>) -> impl Iterator<Item = &'a MetaList> {
    attrs.filter(|a| a.path().is_ident("message_gen")).map(|a| {
        a.meta.require_list().unwrap_or_else(|_| {
            abort!(
                a.span(),
                "message_gen parameters must be a list, i.e. #[message_gen(id)]"
            )
        })
    })
}

fn not_our_attrs<'a>(
    attrs: impl Iterator<Item = &'a Attribute>,
) -> impl Iterator<Item = &'a Attribute> {
    attrs.filter(|a| !a.path().is_ident("message_gen"))
}

/// Calls `each` with every parameter of one `message_gen` attribute, refusing a parameter that
/// is not a single word.
fn parse_parameters(attr: &MetaList, mut each: impl FnMut(&ParseNestedMeta, &Ident)) {
    let r = attr.parse_nested_meta(|meta| {
        let Some(ident) = meta.path.get_ident() else {
            abort!(meta.path.span(), "message_gen parameters are single words");
        };
        each(&meta, ident);
        Ok(())
    });
    if let Err(e) = r {
        abort!(attr.span(), "message_gen attribute parse failed: {}", e);
    }
}

/// The text of a parameter's `= "…"`, if it has one, refused with `refusal` when it is not text.
fn value_of(meta: &ParseNestedMeta, refusal: &str) -> Option<LitStr> {
    let value = meta.value().ok()?;
    match value.parse::<LitStr>() {
        Ok(text) => Some(text),
        Err(_) => abort!(value.span(), "{}", refusal),
    }
}

fn field_specs(fields: FieldsNamed, entity: &Entity) -> Vec<FieldSpec> {
    fields
        .named
        .into_iter()
        .map(|field| field_spec(field, entity))
        .collect()
}

fn field_spec(field: Field, entity: &Entity) -> FieldSpec {
    let mut is_id = false;
    let mut is_permanent = false;
    let mut server_mutable = false;
    let mut is_parent = false;
    let mut is_server_authoritative = false;
    let mut mutable = false;
    let mut is_secret = false;
    let mut secret_updatable = false;
    let mut is_updatable = false;
    let mut with = None;
    let mut defaulted = Defaulted::No;
    let mut record_attrs = Vec::new();
    for attr in our_attrs(field.attrs.iter()) {
        parse_parameters(attr, |meta, ident| match ident.to_string().as_str() {
            "id" => {
                if let Some(s) = value_of(
                    meta,
                    "id value must be unspecified, or \"client_authoritative\"",
                ) && s.value() != "client_authoritative"
                {
                    abort!(
                        s.span(),
                        "must be \"client_authoritative\" or unspecified for default server authority"
                    )
                }
                is_id = true;
            }
            "permanent" => {
                // `permanent = "server_mutable"`: clients set the field at creation and never
                // after, while the server may still change it, so update events carry it and
                // update requests do not.
                if let Some(s) = value_of(
                    meta,
                    "permanent value must be unspecified, or \"server_mutable\"",
                ) {
                    if s.value() != "server_mutable" {
                        abort!(
                            s.span(),
                            "must be \"server_mutable\" or unspecified for a field nothing changes after creation"
                        )
                    }
                    server_mutable = true;
                }
                is_permanent = true;
            }
            "parent" => is_parent = true,
            "server_authoritative" => {
                // `server_authoritative = "mutable"`: the server may change the field after
                // creation, so update events carry it.
                if let Some(s) = value_of(
                    meta,
                    "server_authoritative value must be unspecified, or \"mutable\"",
                ) {
                    if s.value() != "mutable" {
                        abort!(
                            s.span(),
                            "must be \"mutable\" or unspecified for a field that never changes after creation"
                        )
                    }
                    mutable = true;
                }
                is_server_authoritative = true;
            }
            "default" => {
                defaulted = match value_of(meta, "default value must be unspecified, or \"create\"")
                {
                    None => Defaulted::Always,
                    Some(s) if s.value() == "create" => Defaulted::Create,
                    Some(s) => abort!(
                        s.span(),
                        "must be \"create\" for a field only a create request may leave out, or unspecified"
                    ),
                };
            }
            "secret" => {
                // `secret = "updatable"`: an update request may replace it too, as it may a
                // client field, and still never reads it back.
                if let Some(s) =
                    value_of(meta, "secret value must be unspecified, or \"updatable\"")
                {
                    if s.value() != "updatable" {
                        abort!(
                            s.span(),
                            "must be \"updatable\" for a secret an update may replace, or unspecified"
                        )
                    }
                    secret_updatable = true;
                }
                is_secret = true;
            }
            // `with = "path"`: the default a `default` field takes is what the function at `path`
            // returns, rather than its type's.
            "with" => match value_of(
                meta,
                "with names the function a default comes from, as a path in text",
            ) {
                Some(path) => with = Some(path),
                None => abort!(
                    meta.path.span(),
                    "with names the function a default comes from: with = \"path\""
                ),
            },
            "updatable" => is_updatable = true,
            "record" => record_attrs.extend(record_attributes(meta)),
            _ => abort!(
                ident.span(),
                "unrecognized message_gen parameter `{}`",
                ident
            ),
        });
    }
    if is_id && is_server_authoritative {
        abort!(
            field.span(),
            "ids are implicitly server_authoritative, do not explicitly \
            declare them server_authoritative. If you want a client_authoritative id then you \
            can do so with `id = \"client_authoritative\""
        );
    }
    if is_permanent && is_id {
        abort!(
            field.span(),
            "ids are implicitly permanent, do not explicitly declare them permanent"
        );
    }
    if is_permanent && is_server_authoritative {
        abort!(
            field.span(),
            "server_authoritative implies permanent, you don't need both"
        )
    }
    if is_parent && (is_id || is_permanent || is_server_authoritative || is_secret) {
        abort!(
            field.span(),
            "parent fields are implicitly permanent and are supplied through the URL path; \
            do not combine parent with any other annotation"
        )
    }
    if is_secret && is_server_authoritative {
        abort!(
            field.span(),
            "secret fields are always client authoritative"
        )
    }
    if is_secret && is_id {
        abort!(
            field.span(),
            "id fields are widely distributed and thus cannot be secret"
        )
    }
    if is_secret && is_permanent {
        abort!(
            field.span(),
            "the combination of secret and permanent is not implemented"
        )
    }
    if is_updatable && (is_id || is_parent || is_permanent || is_server_authoritative || is_secret)
    {
        abort!(
            field.span(),
            "updatable is a field clients change after creation and do not set at creation; \
            it takes no other kind of field's annotation"
        )
    }
    let kind = if is_id {
        Kind::Id
    } else if is_parent {
        Kind::Parent
    } else if is_permanent {
        Kind::Permanent { server_mutable }
    } else if is_server_authoritative {
        Kind::Server { mutable }
    } else if is_secret {
        Kind::Secret {
            updatable: secret_updatable,
        }
    } else if is_updatable {
        Kind::Updatable
    } else {
        Kind::Client
    };
    if defaulted == Defaulted::Create && !matches!(kind, Kind::Client | Kind::Permanent { .. }) {
        abort!(
            field.span(),
            "default = \"create\" concerns create requests, which carry only client-settable \
            and permanent fields"
        );
    }
    if with.is_some() && defaulted == Defaulted::No {
        abort!(
            field.span(),
            "with says where a default comes from, for a field marked default or default = \"create\""
        );
    }
    if !entity.create && matches!(kind, Kind::Secret { .. } | Kind::Permanent { .. }) {
        abort!(
            field.span(),
            "with no_create there is no create request to carry a secret or permanent field; \
            a field clients never set is server_authoritative"
        );
    }
    if !entity.events
        && matches!(
            kind,
            Kind::Permanent {
                server_mutable: true
            } | Kind::Server { mutable: true }
        )
    {
        abort!(
            field.span(),
            "with no_events no update event carries what the server changes, so a field is \
            server_authoritative or permanent without saying the server changes it"
        );
    }
    if !entity.create && defaulted == Defaulted::Create {
        abort!(
            field.span(),
            "with no_create there is no create request for default = \"create\" to concern"
        );
    }
    if is_secret && !record_attrs.is_empty() {
        abort!(
            field.span(),
            "a secret field is never in the record, so record(...) has nothing to go on"
        );
    }
    FieldSpec {
        field: Field {
            attrs: not_our_attrs(field.attrs.iter()).cloned().collect(),
            ..field
        },
        kind,
        defaulted,
        with,
        record_attrs,
    }
}

/// The attributes inside `record(...)`, each made `#[…]` for the record's field.
fn record_attributes(meta: &ParseNestedMeta) -> Vec<Attribute> {
    let parsed = (|| -> syn::Result<Vec<Meta>> {
        let content;
        syn::parenthesized!(content in meta.input);
        Ok(content
            .parse_terminated(Meta::parse, Token![,])?
            .into_iter()
            .collect())
    })();
    match parsed {
        Ok(metas) => metas.iter().map(|meta| parse_quote!(#[#meta])).collect(),
        Err(e) => abort!(
            e.span(),
            "record(...) holds attributes for the record's field alone, as \
            `record(serde(skip_serializing_if = \"Option::is_none\"))`: {}",
            e
        ),
    }
}

/// Whether an enum's serde attributes tag it by a field of its own (`tag` with no `content`).
fn is_internally_tagged(attributes: &[Attribute]) -> bool {
    let (mut tag, mut content) = (false, false);
    for attribute in attributes {
        if !attribute.path().is_ident("serde") {
            continue;
        }
        let parsed = attribute.parse_nested_meta(|meta| {
            tag |= meta.path.is_ident("tag");
            content |= meta.path.is_ident("content");
            if meta.input.peek(Token![=]) {
                meta.value()?.parse::<syn::Expr>()?;
            }
            Ok(())
        });
        if let Err(error) = parsed {
            abort!(attribute.span(), "{}", error);
        }
    }
    tag && !content
}

/// An enum a newer deployment may add values to: a string enum, or one whose variants a `type` or
/// the like tells apart (`#[serde(tag = "…")]`). A client built with `aspen_wire`'s
/// `unknown_values` feature reads a value it does not know as `Unrecognized` rather than refusing
/// the record or event that holds it; without the feature, as the server builds, the enum is as
/// written. The variant is not `Unknown` because some enums have a value of that name (a gate the
/// deployment cannot tell). `#[open(keep_names)]` keeps the value's name
/// (`Unrecognized(aspen_wire::UnrecognizedName)`), written back as it came, for a list a client
/// sends back whole (a role's permissions); without it, `Unrecognized` holds nothing and cannot be
/// serialized, so a client never sends a value it did not understand.
///
/// `strum::VariantArray` in the enum's derives becomes an impl listing the variants written, so
/// what iterates every variant (a chooser, a list of permissions) never offers `Unrecognized`.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn open(
    attr: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    let attr = proc_macro2::TokenStream::from(attr);
    let keep_names = match attr.clone().into_iter().collect::<Vec<_>>().as_slice() {
        [] => false,
        [proc_macro2::TokenTree::Ident(word)] if word == "keep_names" => true,
        _ => abort!(attr.span(), "open takes nothing, or `keep_names`"),
    };
    let mut item: ItemEnum = parse_macro_input!(input);
    let tagged = is_internally_tagged(&item.attrs);
    if let Some(variant) = item
        .variants
        .iter()
        .find(|variant| !matches!(variant.fields, Fields::Unit))
        && !tagged
    {
        abort!(
            variant.span(),
            "open is for enums of unit variants, which serde writes as strings, and for enums \
            `#[serde(tag = \"…\")]` tags, which serde tells apart by that field"
        );
    }
    if tagged && keep_names {
        abort!(
            attr.span(),
            "keep_names is for a string enum: a tagged value is more than its name"
        );
    }
    if let Some(variant) = item.variants.iter().find(|v| v.ident == "Unrecognized") {
        abort!(
            variant.span(),
            "open adds `Unrecognized` itself; name this variant otherwise"
        );
    }
    let written: Vec<Ident> = item.variants.iter().map(|v| v.ident.clone()).collect();
    let mut variant_array = false;
    for attribute in &mut item.attrs {
        if !attribute.path().is_ident("derive") {
            continue;
        }
        let paths = attribute
            .parse_args_with(syn::punctuated::Punctuated::<syn::Path, Token![,]>::parse_terminated)
            .unwrap_or_else(|error| abort!(attribute.span(), "{}", error));
        let kept: syn::punctuated::Punctuated<syn::Path, Token![,]> = paths
            .into_iter()
            .filter(|path| {
                let is_variant_array = path
                    .segments
                    .last()
                    .is_some_and(|last| last.ident == "VariantArray");
                variant_array |= is_variant_array;
                !is_variant_array
            })
            .collect();
        *attribute = parse_quote!(#[derive(#kept)]);
    }
    item.attrs.retain(|attribute| {
        !attribute
            .meta
            .require_list()
            .is_ok_and(|list| list.path.is_ident("derive") && list.tokens.is_empty())
    });
    let unrecognized: syn::Variant = if keep_names {
        parse_quote! {
            /// A value this build does not know, from a newer deployment, kept by its name and
            /// written back as it came. Only a client reads one (`unknown_values`).
            #[cfg(feature = "unknown_values")]
            #[serde(untagged)]
            Unrecognized(::aspen_wire::UnrecognizedName)
        }
    } else {
        parse_quote! {
            /// A value this build does not know, from a newer deployment. Only a client reads one
            /// (`unknown_values`), and none is ever written.
            #[cfg(feature = "unknown_values")]
            #[serde(other, skip_serializing)]
            Unrecognized
        }
    };
    item.variants.push(unrecognized);
    let ident = &item.ident;
    let variants = variant_array.then(|| {
        quote! {
            impl ::strum::VariantArray for #ident {
                const VARIANTS: &'static [Self] = &[#(Self::#written),*];
            }
        }
    });
    quote! {
        #item
        #variants
    }
    .into()
}
