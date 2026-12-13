//! Derive macros for game messages: they generate the bit-level encoding from the struct definition, in field order,
//! the way NexusForever's hand-written `Read`/`Write` methods do.
//!
//! - `#[derive(Field)]` on a struct (nested structure) or a C-like enum (written as its discriminant).
//! - `#[derive(Message)]` with `#[message(server, opcode = Name)]` or `#[message(client, opcode = Name)]`: also
//!   implements the message traits of `starcore_protocol`.
//!
//! Field attributes, `#[field(...)]`:
//!
//! | Option | Meaning | Default |
//! |---|---|---|
//! | `bits = N` | width of an integer or enum | the type's width (enum: its own `#[field(bits = N)]`) |
//! | `count = N` | width of a `Vec`'s element count | 32 |
//! | `ascii` | `String` as an ASCII string | wide (UTF-16) string |
//! | `fixed` | `String` as a fixed wide string (u16 length including the NUL) | wide string |
//! | `packed` | `f32` as a packed half float | 32-bit float |
//!
//! `Vec<T>` is a count then the elements, `[T; N]` the elements alone, `Option<T>` a presence bit then the value.
//! Options other than `count` apply to the elements of a `Vec`, an array or an `Option`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, PathArguments, Type, parse_macro_input};

#[derive(Default, Clone)]
struct Options {
    bits: Option<syn::Expr>,
    count: Option<syn::Expr>,
    ascii: bool,
    fixed: bool,
    packed: bool,
}

fn options(attrs: &[syn::Attribute]) -> syn::Result<Options> {
    let mut options = Options::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("field")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("bits") {
                options.bits = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("count") {
                options.count = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("ascii") {
                options.ascii = true;
            } else if meta.path.is_ident("fixed") {
                options.fixed = true;
            } else if meta.path.is_ident("packed") {
                options.packed = true;
            } else {
                return Err(meta.error("unknown field option"));
            }
            Ok(())
        })?;
    }
    Ok(options)
}

/// `Vec<T>`, `Option<T>`: the wrapper name and `T`.
fn wrapper(ty: &Type) -> Option<(String, &Type)> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    let name = segment.ident.to_string();
    if name != "Vec" && name != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else { return None };
    match args.args.first()? {
        GenericArgument::Type(inner) => Some((name, inner)),
        _ => None,
    }
}

fn is(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.is_ident(name))
}

fn bits_option(options: &Options) -> Tokens {
    match &options.bits {
        Some(bits) => quote!(::core::option::Option::Some(#bits)),
        None => quote!(::core::option::Option::None),
    }
}

/// Code writing `value` (an expression of type `&ty`).
fn write(ty: &Type, value: Tokens, options: &Options) -> Tokens {
    let p = quote!(::starcore_protocol);
    if let Some((kind, inner)) = wrapper(ty) {
        let element = write(inner, quote!(item), &Options { count: None, ..options.clone() });
        return if kind == "Vec" {
            let count = options.count.clone().map(|c| quote!(#c)).unwrap_or(quote!(32));
            quote! {
                w.write_bits((#value).len() as u64, #count);
                for item in (#value).iter() { #element }
            }
        } else {
            quote! {
                w.write_bool((#value).is_some());
                if let ::core::option::Option::Some(item) = (#value).as_ref() { #element }
            }
        };
    }
    if let Type::Array(array) = ty {
        let element = write(&array.elem, quote!(item), options);
        return quote!(for item in (#value).iter() { #element });
    }
    if is(ty, "String") {
        return if options.ascii {
            quote!(w.write_string(#value);)
        } else if options.fixed {
            quote!(w.write_fixed_wide_string(#value);)
        } else {
            quote!(w.write_wide_string(#value);)
        };
    }
    if is(ty, "f32") && options.packed {
        return quote!(w.write_packed_f32(*(#value)););
    }
    let bits = bits_option(options);
    quote!(#p::field::Field::write_field(#value, w, #bits);)
}

/// An expression reading a `ty`.
fn read(ty: &Type, options: &Options) -> Tokens {
    let p = quote!(::starcore_protocol);
    if let Some((kind, inner)) = wrapper(ty) {
        let element = read(inner, &Options { count: None, ..options.clone() });
        return if kind == "Vec" {
            let count = options.count.clone().map(|c| quote!(#c)).unwrap_or(quote!(32));
            quote! {{
                let count = r.read_bits(#count)? as usize;
                // The count comes from the network: grow as elements arrive rather than trusting it.
                let mut items = ::std::vec::Vec::with_capacity(count.min(256));
                for _ in 0..count { items.push(#element); }
                items
            }}
        } else {
            quote!(if r.read_bool()? { ::core::option::Option::Some(#element) } else { ::core::option::Option::None })
        };
    }
    if let Type::Array(array) = ty {
        let element = read(&array.elem, options);
        let length = &array.len;
        let elem_ty = &array.elem;
        return quote! {{
            let mut items = ::std::vec::Vec::with_capacity(#length);
            for _ in 0..#length { items.push(#element); }
            <[#elem_ty; #length]>::try_from(items)
                .map_err(|_| #p::ReadError::InvalidValue("array length"))?
        }};
    }
    if is(ty, "String") {
        return if options.ascii {
            quote!(r.read_string()?)
        } else if options.fixed {
            quote!(r.read_fixed_wide_string()?)
        } else {
            quote!(r.read_wide_string()?)
        };
    }
    if is(ty, "f32") && options.packed {
        return quote!(r.read_packed_f32()?);
    }
    let bits = bits_option(options);
    quote!(<#ty as #p::field::Field>::read_field(r, #bits)?)
}

fn struct_impl(input: &DeriveInput, fields: &Fields) -> syn::Result<Tokens> {
    let p = quote!(::starcore_protocol);
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let (writes, constructor) = match fields {
        Fields::Named(named) => {
            let mut writes = Vec::new();
            let mut reads = Vec::new();
            for field in &named.named {
                let ident = field.ident.as_ref().expect("named field");
                let options = options(&field.attrs)?;
                writes.push(write(&field.ty, quote!(&self.#ident), &options));
                let value = read(&field.ty, &options);
                reads.push(quote!(#ident: #value));
            }
            (writes, quote!(Self { #(#reads),* }))
        }
        Fields::Unit => (Vec::new(), quote!(Self)),
        Fields::Unnamed(_) => return Err(syn::Error::new(fields.span(), "use named fields")),
    };
    Ok(quote! {
        impl #impl_generics #p::field::Field for #name #ty_generics #where_clause {
            #[allow(unused_variables)]
            fn write_field(&self, w: &mut #p::BitWriter, _bits: ::core::option::Option<u32>) {
                #(#writes)*
            }
            #[allow(unused_variables)]
            fn read_field(
                r: &mut #p::BitReader<'_>,
                _bits: ::core::option::Option<u32>,
            ) -> ::core::result::Result<Self, #p::ReadError> {
                ::core::result::Result::Ok(#constructor)
            }
        }
    })
}

fn enum_impl(input: &DeriveInput, data: &syn::DataEnum) -> syn::Result<Tokens> {
    let p = quote!(::starcore_protocol);
    let name = &input.ident;
    let default_bits = options(&input.attrs)?
        .bits
        .ok_or_else(|| syn::Error::new(input.ident.span(), "enums need #[field(bits = N)]"))?;
    let mut to_value = Vec::new();
    let mut from_value = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new(variant.span(), "only C-like enums are supported"));
        }
        let (_, discriminant) = variant
            .discriminant
            .as_ref()
            .ok_or_else(|| syn::Error::new(variant.span(), "give every variant an explicit value"))?;
        let ident = &variant.ident;
        to_value.push(quote!(Self::#ident => (#discriminant) as u64));
        from_value.push(quote!(v if v == (#discriminant) as u64 => Self::#ident));
    }
    let name_text = name.to_string();
    Ok(quote! {
        impl #p::field::Field for #name {
            fn write_field(&self, w: &mut #p::BitWriter, bits: ::core::option::Option<u32>) {
                let value = match self { #(#to_value),* };
                w.write_bits(value, bits.unwrap_or(#default_bits));
            }
            fn read_field(
                r: &mut #p::BitReader<'_>,
                bits: ::core::option::Option<u32>,
            ) -> ::core::result::Result<Self, #p::ReadError> {
                ::core::result::Result::Ok(match r.read_bits(bits.unwrap_or(#default_bits))? {
                    #(#from_value,)*
                    _ => return ::core::result::Result::Err(#p::ReadError::InvalidValue(#name_text)),
                })
            }
        }
    })
}

fn field_impl(input: &DeriveInput) -> syn::Result<Tokens> {
    match &input.data {
        Data::Struct(data) => struct_impl(input, &data.fields),
        Data::Enum(data) => enum_impl(input, data),
        Data::Union(_) => Err(syn::Error::new(input.span(), "unions are not supported")),
    }
}

/// Implements `starcore_protocol::field::Field`.
#[proc_macro_derive(Field, attributes(field))]
pub fn derive_field(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    field_impl(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Implements `Field` and the message traits; needs `#[message(server|client, opcode = Name)]`.
#[proc_macro_derive(Message, attributes(field, message))]
pub fn derive_message(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    message_impl(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}

fn message_impl(input: &DeriveInput) -> syn::Result<Tokens> {
    let p = quote!(::starcore_protocol);
    let mut direction = None;
    let mut opcode = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("message")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("server") || meta.path.is_ident("client") {
                direction = meta.path.get_ident().map(ToString::to_string);
            } else if meta.path.is_ident("opcode") {
                opcode = Some(meta.value()?.parse::<syn::Ident>()?);
            } else {
                return Err(meta.error("expected server, client or opcode = Name"));
            }
            Ok(())
        })?;
    }
    let span = input.ident.span();
    let opcode = opcode.ok_or_else(|| syn::Error::new(span, "missing #[message(opcode = Name)]"))?;
    let direction =
        direction.ok_or_else(|| syn::Error::new(span, "missing #[message(server)] or #[message(client)]"))?;
    let field = field_impl(input)?;
    let name = &input.ident;
    let traits = if direction == "server" {
        quote! {
            impl #p::ServerMessage for #name {
                const OPCODE: #p::Opcode = #p::Opcode::#opcode;
                fn write(&self, w: &mut #p::BitWriter) {
                    #p::field::Field::write_field(self, w, ::core::option::Option::None)
                }
            }
            impl #p::message::ServerMessageRead for #name {
                const OPCODE: #p::Opcode = #p::Opcode::#opcode;
                fn read(r: &mut #p::BitReader<'_>) -> ::core::result::Result<Self, #p::ReadError> {
                    <Self as #p::field::Field>::read_field(r, ::core::option::Option::None)
                }
            }
        }
    } else {
        quote! {
            impl #p::ClientMessage for #name {
                const OPCODE: #p::Opcode = #p::Opcode::#opcode;
                fn read(r: &mut #p::BitReader<'_>) -> ::core::result::Result<Self, #p::ReadError> {
                    <Self as #p::field::Field>::read_field(r, ::core::option::Option::None)
                }
            }
            impl #p::message::ClientMessageWrite for #name {
                const OPCODE: #p::Opcode = #p::Opcode::#opcode;
                fn write(&self, w: &mut #p::BitWriter) {
                    #p::field::Field::write_field(self, w, ::core::option::Option::None)
                }
            }
        }
    };
    Ok(quote!(#field #traits))
}
