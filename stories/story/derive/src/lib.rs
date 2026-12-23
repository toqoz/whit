//! The derive macros of `whit-story`.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{
    Data, DeriveInput, Error, Fields, Result, ext::IdentExt, parse_macro_input, spanned::Spanned,
};

#[proc_macro_derive(Component, attributes(component, bind))]
pub fn component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_component(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

#[proc_macro_derive(Arg)]
pub fn arg(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_arg(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand_component(input: &DeriveInput) -> Result<Tokens> {
    let Data::Struct(data) = &input.data else {
        return Err(Error::new(input.span(), "a component is a struct"));
    };
    let mut only = None;
    for attr in &input.attrs {
        if attr.path().is_ident("component") {
            attr.parse_nested_meta(|meta| {
                let platform = ["ios", "android"]
                    .into_iter()
                    .position(|name| meta.path.is_ident(name))
                    .ok_or_else(|| meta.error("expected ios or android"))?;
                if only.replace(platform).is_some() {
                    return Err(meta.error("without this, a component is on both"));
                }
                Ok(())
            })?;
        }
    }
    let only = only.map(|platform| {
        let platform = [quote!(Ios), quote!(Android)][platform].clone();
        quote! {
            const ONLY: ::core::option::Option<::whit_story::wire::Platform> =
                ::core::option::Option::Some(::whit_story::wire::Platform::#platform);
        }
    });
    let args = fields(&data.fields)?;
    implement(input, quote!(::whit_story::Component), |name| {
        quote! {
            const NAME: &'static str = #name;
            #only
            fn args(&self) -> ::std::vec::Vec<::whit_story::wire::Field> {
                #args
            }
        }
    })
}

fn expand_arg(input: &DeriveInput) -> Result<Tokens> {
    let value = match &input.data {
        Data::Struct(data) => {
            let fields = fields(&data.fields)?;
            quote!(::whit_story::wire::Value::Record(#fields))
        }
        Data::Enum(data) => {
            let mut arms = vec![];
            for variant in &data.variants {
                if !matches!(variant.fields, Fields::Unit) {
                    return Err(Error::new(
                        variant.span(),
                        "a story cannot use a variant with fields yet",
                    ));
                }
                let (ident, name) = (&variant.ident, variant.ident.unraw().to_string());
                arms.push(quote!(Self::#ident => #name));
            }
            quote! {
                ::whit_story::wire::Value::Case(::std::string::String::from(match self {
                    #(#arms,)*
                }))
            }
        }
        Data::Union(_) => return Err(Error::new(input.span(), "expected a struct or an enum")),
    };
    implement(input, quote!(::whit_story::Arg), |name| {
        quote! {
            fn describe() -> ::whit_story::wire::Type {
                ::whit_story::wire::Type::Named(::std::string::String::from(#name))
            }
            fn value(&self) -> ::whit_story::wire::Value {
                #value
            }
        }
    })
}

fn implement(
    input: &DeriveInput,
    interface: Tokens,
    body: impl FnOnce(String) -> Tokens,
) -> Result<Tokens> {
    if !input.generics.params.is_empty() {
        return Err(Error::new(
            input.generics.span(),
            "a story needs the exact types",
        ));
    }
    let ident = &input.ident;
    let body = body(ident.unraw().to_string());
    Ok(quote! {
        #[automatically_derived]
        impl #interface for #ident {
            #body
        }
    })
}

/// The arguments, in the order of the fields.
fn fields(fields: &Fields) -> Result<Tokens> {
    if let Fields::Unnamed(fields) = fields {
        return Err(Error::new(fields.span(), "name each argument"));
    }
    let fields = fields.iter().map(|field| {
        let (ident, ty) = (field.ident.as_ref().unwrap(), &field.ty);
        let name = ident.unraw().to_string();
        let bind = field.attrs.iter().any(|attr| attr.path().is_ident("bind"));
        quote! {
            ::whit_story::wire::Field {
                name: ::std::string::String::from(#name),
                bind: #bind,
                kind: <#ty as ::whit_story::Arg>::describe(),
                value: ::whit_story::Arg::value(&self.#ident),
            }
        }
    });
    Ok(quote!(::std::vec![#(#fields),*]))
}
