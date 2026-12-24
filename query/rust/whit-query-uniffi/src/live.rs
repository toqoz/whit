use heck::ToLowerCamelCase;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Error, FnArg, Ident, ImplItem, ImplItemFn, ItemImpl, Pat, ReturnType, Type, ext::IdentExt,
};

/// Members of the generated Swift and Kotlin models, private ones included.
/// An input takes its field's name, so it cannot use one of these.
const TAKEN: &[&str] = &[
    "action",
    "attach",
    "background",
    "close",
    "closed",
    "command",
    "connect",
    "edit",
    "flush",
    "hold",
    "open",
    "openError",
    "opening",
    "reusable",
    "scope",
    "show",
    "snapshots",
    "source",
    "state",
    "submit",
];

/// The inputs whose text or value the native view can hold by itself.
fn is_input(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| {
        s.arguments.is_none() && (s.ident == "String" || s.ident == "bool")
    }))
}

fn output(method: &ImplItemFn) -> syn::Result<&Type> {
    match &method.sig.output {
        ReturnType::Type(_, ty) => Ok(ty),
        ReturnType::Default => Err(Error::new_spanned(
            &method.sig,
            "expected a method returning the state",
        )),
    }
}

fn borrows_self(method: &ImplItemFn, inputs: usize) -> syn::Result<()> {
    let shared = method
        .sig
        .receiver()
        .is_some_and(|r| r.reference.is_some() && r.mutability.is_none());
    if !shared || method.sig.inputs.len() != inputs + 1 {
        let expected = if inputs == 0 { "only &self" } else { "&self" };
        return Err(Error::new_spanned(
            &method.sig,
            format!("{} must take {expected}", method.sig.ident),
        ));
    }
    Ok(())
}

fn same(a: &Type, b: &Type) -> bool {
    quote!(#a).to_string() == quote!(#b).to_string()
}

pub fn expand(name: Ident, item: ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() || !item.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &item.self_ty,
            "live_model belongs on the inherent impl of a uniffi::Object without generics",
        ));
    }
    if let Some(export) = item.attrs.iter().find(|a| {
        a.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "export")
    }) {
        return Err(Error::new_spanned(
            export,
            "live_model already exports this block. Remove this attribute",
        ));
    }
    let find = |wanted: &str| {
        item.items.iter().find_map(|i| match i {
            ImplItem::Fn(f) if f.sig.ident == wanted => Some(f),
            _ => None,
        })
    };
    let read = find("state").ok_or_else(|| {
        Error::new_spanned(
            &item.self_ty,
            "live_model needs fn state(&self) returning a record",
        )
    })?;
    borrows_self(read, 0)?;
    let state = output(read)?;

    let mut inputs = Vec::new();
    if let Some(edit) = find("edit") {
        borrows_self(edit, edit.sig.inputs.len().saturating_sub(1).max(1))?;
        if !same(output(edit)?, state) {
            return Err(Error::new_spanned(
                &edit.sig.output,
                "edit must return the same type as state, without waiting for a save",
            ));
        }
        let typed: Vec<_> = edit
            .sig
            .inputs
            .iter()
            .filter_map(|arg| match arg {
                FnArg::Typed(arg) => Some(arg),
                FnArg::Receiver(_) => None,
            })
            .collect();
        for arg in &typed {
            let Pat::Ident(field) = &*arg.pat else {
                return Err(Error::new_spanned(&arg.pat, "expected a field name"));
            };
            if !is_input(&arg.ty) {
                return Err(Error::new_spanned(
                    &arg.ty,
                    "an input must be String or bool. Change other values through a command",
                ));
            }
            // `base_title` beside `title` receives what the field held before.
            let base = field.ident.to_string();
            let edited = base.strip_prefix("base_").and_then(|name| {
                typed
                    .iter()
                    .find(|a| matches!(&*a.pat, Pat::Ident(f) if f.ident.unraw() == name))
            });
            if let Some(edited) = edited {
                if !same(&edited.ty, &arg.ty) {
                    return Err(Error::new_spanned(
                        &arg.ty,
                        format!("{base} must have the type of the input it belongs to"),
                    ));
                }
                continue;
            }
            let native = field.ident.unraw().to_string().to_lower_camel_case();
            if TAKEN.contains(&native.as_str()) {
                return Err(Error::new_spanned(
                    &field.ident,
                    format!("the generated model already has {native}. Rename this field"),
                ));
            }
            inputs.push((&field.ident, &arg.ty));
        }
    }
    if let Some(flush) = find("flush") {
        borrows_self(flush, 0)?;
        let first = match output(flush)? {
            Type::Path(path) => path.path.segments.last().and_then(|s| {
                let syn::PathArguments::AngleBracketed(args) = &s.arguments else {
                    return None;
                };
                match args.args.first() {
                    Some(syn::GenericArgument::Type(ty)) if s.ident == "Result" => Some(ty),
                    _ => None,
                }
            }),
            _ => None,
        };
        if !first.is_some_and(|ty| same(ty, state)) {
            return Err(Error::new_spanned(
                &flush.sig.output,
                "flush must return Result with the same type as state",
            ));
        }
    }
    if let Some(closed) = find("is_closed") {
        borrows_self(closed, 0)?;
        if !same(output(closed)?, &syn::parse_quote!(bool)) {
            return Err(Error::new_spanned(
                &closed.sig.output,
                "is_closed must return bool",
            ));
        }
    }
    if let Some(command) = find("command")
        && (command.sig.receiver().is_none() || command.sig.inputs.len() != 1)
    {
        return Err(Error::new_spanned(
            &command.sig,
            "command must take only self and return the shared command handle",
        ));
    }

    let source = &item.self_ty;
    let listener = format_ident!("{name}ModelListener");
    let error = format_ident!("{name}ModelListenerError");
    let (fields, types): (Vec<_>, Vec<_>) = inputs.into_iter().unzip();
    Ok(quote! {
        #[::uniffi::export]
        #item

        ::whit_query::__private::callback_error!(pub #error);

        #[::uniffi::export(callback_interface)]
        pub trait #listener: Send + Sync {
            fn changed(&self, state: #state) -> ::std::result::Result<(), #error>;
        }

        // The native models order states by sequence and fill each input
        // from the field of the same name.
        const _: fn(&#state) = |state| {
            let _: &u64 = &state.sequence;
            #(let _: &#types = &state.#fields;)*
        };

        #[::uniffi::export]
        impl #source {
            pub fn add_model_listener(&self, listener: Box<dyn #listener>) -> u64 {
                let listeners: &::whit_query::live::Listeners<#state> = &self.listeners;
                listeners.add(move |state| listener.changed(state).is_ok())
            }

            pub fn remove_model_listener(&self, id: u64) {
                self.listeners.remove(id);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(body: TokenStream) -> String {
        let item = syn::parse_quote!(impl Editor { #body });
        match expand(syn::parse_quote!(Note), item) {
            Ok(tokens) => {
                syn::parse2::<syn::File>(tokens).unwrap();
                String::new()
            }
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn a_block_that_cannot_back_a_model_is_refused() {
        let state = quote!(
            fn state(&self) -> NoteState {
                todo!()
            }
        );
        assert_eq!(error(state.clone()), "");
        assert_eq!(
            error(quote! {
                #state
                fn edit(&self, base_text: String, text: String, pinned: bool) -> NoteState { todo!() }
                fn flush(&self) -> Result<NoteState, Failure> { todo!() }
                fn is_closed(&self) -> bool { todo!() }
                fn command(self: Arc<Self>) -> Arc<NoteCommand> { todo!() }
                fn other(&self, id: u32) {}
            }),
            ""
        );
        for (body, expected) in [
            (quote!(), "needs fn state"),
            (
                quote!(
                    fn state(&mut self) -> NoteState {}
                ),
                "must take only &self",
            ),
            (
                quote!(#state fn edit(&self) -> NoteState {}),
                "must take &self",
            ),
            (
                quote!(#state fn edit(&self, text: String) {}),
                "returning the state",
            ),
            (
                quote!(#state fn edit(&self, text: String) -> Other {}),
                "same type as state",
            ),
            (
                quote!(#state fn edit(&self, size: u32) -> NoteState {}),
                "String or bool",
            ),
            (
                quote!(#state fn edit(&self, open_error: String) -> NoteState {}),
                "already has openError",
            ),
            (
                quote!(#state fn edit(&self, base_text: bool, text: String) -> NoteState {}),
                "type of the input",
            ),
            (quote!(#state fn flush(&self) -> NoteState {}), "Result"),
            (quote!(#state fn is_closed(&self) -> u8 {}), "bool"),
            (
                quote!(#state fn command(&self, id: u32) -> Arc<NoteCommand> {}),
                "only self",
            ),
        ] {
            let found = error(body);
            assert!(found.contains(expected), "{expected}: {found}");
        }
    }

    #[test]
    fn the_mark_belongs_on_a_plain_block() {
        for item in [
            syn::parse_quote!(impl Trait for Editor { fn state(&self) -> S {} }),
            syn::parse_quote!(
                #[uniffi::export]
                impl Editor {
                    fn state(&self) -> S {}
                }
            ),
        ] {
            assert!(expand(syn::parse_quote!(Note), item).is_err());
        }
    }
}
