use ::serde;
use proc_macro2::TokenStream as TokenStream2;
use quote::{ToTokens, format_ident, quote};
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::Path;
use syn::punctuated::Punctuated;
use syn::visit_mut::{self, VisitMut};

#[derive(Debug, serde::Deserialize)]
struct SyscallSpec {
    syscall_api_version: ApiVersion,
    syscall_input_count: usize,
    type_mappings: Vec<TypeMapping>,
    syscalls: Vec<Syscall>,
}

/// The syscall API version; syscalls.yaml states its rules.
#[derive(Debug, serde::Deserialize)]
struct ApiVersion {
    major: u32,
    minor: u32,
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

#[derive(Debug, serde::Deserialize)]
struct Syscall {
    name: String,
    number: i32,
    #[serde(default)]
    inputs: Vec<Arg>,
    #[serde(default)]
    outputs: Vec<Arg>,
    #[serde(default = "default_true")]
    returns: bool, // default to true
    /// The minor version of the syscall API that introduced the syscall.
    since_minor: u32,
    /// Outside the API's compatibility contract.
    #[serde(default)]
    experimental: bool,
}

#[derive(Debug, serde::Deserialize)]
struct TypeMapping {
    base_name: String,
    rust_name: String,
    /// The type is passed by value in a single syscall slot, rather than by
    /// reference. It must fit in 32 bits. This is the only place a syscall
    /// argument's passing mode is set: an argument of an unmapped type, or of
    /// a mapped type without this flag, is passed by reference.
    #[serde(default = "default_false")]
    primitive_type: bool,
    /// Enum types and other tuple structs with a public `.0` (e.g.
    /// `TransactionStatistic(i32)`) pass `.0 as SyscallWord` when passed by
    /// value.
    #[serde(default = "default_false")]
    dot_zero_type: bool,
}

#[derive(Debug)]
struct TypeInfo {
    rust_name: String,
    primitive_type: bool,
    dot_zero_type: bool,
}

type TypeMap = HashMap<String, TypeInfo>;

impl SyscallSpec {
    pub fn get_type_map(&self) -> TypeMap {
        let mut out: HashMap<String, TypeInfo> = HashMap::new();
        for elt in &self.type_mappings {
            out.insert(
                elt.base_name.clone(),
                TypeInfo {
                    rust_name: elt.rust_name.clone(),
                    primitive_type: elt.primitive_type,
                    dot_zero_type: elt.dot_zero_type,
                },
            );
        }
        out
    }
}

impl Syscall {
    pub fn return_type(&self) -> TokenStream2 {
        if self.returns {
            return quote! {
                SyscallResult<()>
            };
        }
        quote! {
            !
        }
    }
}

enum ArgMapped {
    Span {
        is_input: bool,
    },
    FixedSize {
        ty: TokenStream2,
        is_input: bool,
        is_primitive: bool,
        is_optional: bool,
    },
}

impl ArgMapped {
    fn is_input(&self) -> bool {
        match *self {
            ArgMapped::Span { is_input } => is_input,
            ArgMapped::FixedSize { is_input, .. } => is_input,
        }
    }

    fn is_primitive(&self) -> bool {
        match *self {
            ArgMapped::FixedSize { is_primitive, .. } => is_primitive,
            _ => false,
        }
    }

    fn is_optional(&self) -> bool {
        match *self {
            ArgMapped::FixedSize { is_optional, .. } => is_optional,
            _ => false,
        }
    }

    fn to_uninit_param(&self) -> TokenStream2 {
        match *self {
            ArgMapped::Span { is_input } => {
                if is_input {
                    quote! { &[u8] }
                } else {
                    quote! { &mut [::core::mem::MaybeUninit<u8>] }
                }
            }
            ArgMapped::FixedSize {
                ref ty,
                is_input,
                is_primitive,
                is_optional,
            } => {
                let mut ty = if is_input {
                    if is_primitive && !is_optional {
                        quote! { #ty }
                    } else {
                        quote! { &#ty }
                    }
                } else {
                    quote! { &mut ::core::mem::MaybeUninit<#ty> }
                };

                if is_optional {
                    ty = quote! { Option<#ty> };
                }

                ty
            }
        }
    }

    fn to_raw_param(&self) -> TokenStream2 {
        let mut ty = match self {
            ArgMapped::Span { .. } => quote! { [u8] },
            ArgMapped::FixedSize { ty, .. } => {
                quote! { #ty }
            }
        };

        if self.is_input() {
            if !self.is_primitive() || self.is_optional() {
                ty = quote! { &#ty };
            }
        } else {
            ty = quote! { &mut #ty };
        }

        if self.is_optional() {
            ty = quote! { Option<#ty> };
        }

        ty
    }
}

#[derive(Debug, serde::Deserialize)]
struct Arg {
    name: String,

    #[serde(default)]
    span_argument: bool,

    typename: Option<String>,

    #[serde(default)]
    optional: bool, // default to false
}

impl Arg {
    fn is_span_argument(&self) -> bool {
        self.span_argument
    }

    fn formatted_name(&self) -> proc_macro2::Ident {
        syn::Ident::new(&self.name, proc_macro2::Span::call_site())
    }

    fn get_type_details<'a>(
        &self,
        type_map: &'a TypeMap,
    ) -> Option<&'a TypeInfo> {
        // Return `None` if we have no typename
        let typename: &str = self.typename.as_ref()?.as_ref();

        type_map.get(typename)
    }

    fn fixed_size_type(&self, type_map: &TypeMap) -> Option<TokenStream2> {
        // Return `None` if we have no typename
        let mut typename: &str = self.typename.as_ref()?.as_ref();

        // Possibly translate via the type map
        if let Some(type_details) = type_map.get(typename) {
            typename = &type_details.rust_name;
        }

        // It's an unmapped identifier or some other kind of type expression
        match syn::parse_str::<syn::Type>(typename) {
            Ok(ty) => Some(ty.into_token_stream()),
            Err(e) => {
                let err = syn::Error::new(
                    e.span(),
                    format!(
                        "syscall arg `{}`: couldn't parse `typename` field as a type expression: \"{}\"",
                        self.name, typename
                    ),
                );
                Some(err.into_compile_error())
            }
        }
    }

    /// Whether this arg's type is passed by value, which only its
    /// `type_mappings` entry decides.
    fn is_primitive(&self, type_map: &TypeMap) -> bool {
        self.get_type_details(type_map)
            .is_some_and(|type_details| type_details.primitive_type)
    }

    fn is_dot_zero_type(&self, type_map: &TypeMap) -> bool {
        if let Some(type_details) = self.get_type_details(type_map) {
            type_details.dot_zero_type
        } else {
            false
        }
    }

    fn mapped(&self, is_input: bool, type_map: &TypeMap) -> ArgMapped {
        if self.is_span_argument() {
            ArgMapped::Span { is_input }
        } else if let Some(ty) = self.fixed_size_type(type_map) {
            ArgMapped::FixedSize {
                ty,
                is_input,
                is_primitive: self.is_primitive(type_map),
                is_optional: self.optional,
            }
        } else {
            panic!("{}", self.unknown_type_message());
        }
    }

    /// Diagnostic for an arg that is neither a span argument nor has a
    /// resolvable `typename`. Kept in one place so every rejection site
    /// names the offending arg the same way.
    fn unknown_type_message(&self) -> String {
        format!(
            "syscall arg `{}` has unknown type: `span_argument` is false and \
             `typename` is {}; add a `typename` (or a type_mappings entry \
             for it) in syscalls.yaml",
            self.name,
            match self.typename.as_deref() {
                Some(t) => format!("\"{t}\""),
                None => "missing".to_string(),
            }
        )
    }

    /// Lowers this argument into one or more syscall slots, each a
    /// `SyscallWord` (pointer-width: `u32` on riscv32, `u64` on native). The
    /// `SyscallWord` alias is resolved in the consuming crate, so each cast is
    /// correct for the target the bindings are compiled for.
    pub fn to_words(
        &self,
        type_map: &TypeMap,
        is_input: bool,
    ) -> Vec<TokenStream2> {
        let name = self.formatted_name();

        if self.is_span_argument() {
            let span_len = quote! { #name.len() as SyscallWord };
            let span_ptr = if is_input {
                quote! {
                    #name.as_ptr() as SyscallWord
                }
            } else {
                quote! {
                    #name.as_mut_ptr() as SyscallWord
                }
            };
            vec![span_ptr, span_len]
        } else if let Some(arg_ty) = self.fixed_size_type(type_map) {
            // Every slot that is not a by-value primitive carries the address
            // of the argument itself, taken by casting the reference. That
            // works for any type, where `.as_ptr()` needs one that has it
            // (arrays, slices, `MaybeUninit`); for those it gives the same
            // address.
            let arg = if self.optional {
                assert!(is_input);
                quote! {
                    match #name {
                        Some(x) => x as *const _ as SyscallWord,
                        None => SyscallWord::MAX,
                    }
                }
            } else if is_input && self.is_primitive(type_map) {
                // A primitive input is passed by value in a single slot, so
                // it MUST fit in a `SyscallWord`. On riscv32 that slot is
                // 32 bits, so this assertion (resolved per-target in the
                // consuming crate) turns an oversized by-value argument into
                // a compile error instead of a silent truncation. Wider
                // values must be passed by reference.
                let value = if self.is_dot_zero_type(type_map) {
                    quote! { #name.0 }
                } else {
                    quote! { #name }
                };
                quote! {
                    {
                        const _: () = assert!(
                            ::core::mem::size_of::<#arg_ty>()
                                <= ::core::mem::size_of::<SyscallWord>(),
                            "syscall by-value primitive argument is wider than a syscall word; pass it by reference instead"
                        );
                        #value as SyscallWord
                    }
                }
            } else if is_input {
                quote! { #name as *const _ as SyscallWord }
            } else {
                // Outputs are always written through a pointer, whether or
                // not their type is primitive.
                quote! { #name as *mut _ as SyscallWord }
            };

            vec![arg]
        } else {
            panic!("{}", self.unknown_type_message());
        }
    }

    pub fn to_uninit_param(
        &self,
        is_input: bool,
        type_map: &TypeMap,
    ) -> TokenStream2 {
        let name = self.formatted_name();
        let uninit_ty = self.mapped(is_input, type_map).to_uninit_param();

        quote! {
            #name: #uninit_ty
        }
    }

    pub fn to_raw_param(
        &self,
        is_input: bool,
        type_map: &TypeMap,
    ) -> TokenStream2 {
        let name = self.formatted_name();
        let raw_ty = self.mapped(is_input, type_map).to_raw_param();

        quote! {
            #name: #raw_ty
        }
    }

    pub fn rust_type(&self, type_map: &TypeMap) -> TokenStream2 {
        if self.is_span_argument() {
            quote! { () } // Spans don't have a simple return type
        } else if let Some(ty) = self.fixed_size_type(type_map) {
            ty
        } else {
            quote! { () }
        }
    }

    // raw_SYSCALL wraps uninit_SYSCALL, getting rid of the MaybeUninit usage.
    // These return the arguments forwarded to the uninit_SYSCALL call.
    pub fn to_raw_through_call(
        &self,
        is_input: bool,
        type_map: &TypeMap,
    ) -> TokenStream2 {
        let name = self.formatted_name();

        if is_input {
            return quote! { #name };
        }
        if self.is_span_argument() {
            return quote! {

                unsafe {core::mem::transmute::<&mut [u8], &mut [::core::mem::MaybeUninit<u8>]>(#name)}
            };
        }
        if let Some(ty) = self.fixed_size_type(type_map) {
            return quote! {
                unsafe {core::mem::transmute::<&mut #ty, &mut ::core::mem::MaybeUninit<#ty>>(#name)}
            };
        }

        panic!("{}", self.unknown_type_message());
    }
}

fn generate_uninit_syscall_inputs(
    syscall: &Syscall,
    type_map: &TypeMap,
) -> Vec<TokenStream2> {
    // inputs
    let mut args: Vec<TokenStream2> = syscall
        .inputs
        .iter()
        .map(|inp| inp.to_uninit_param(true, type_map))
        .collect();

    // outputs
    let output_args: Vec<TokenStream2> = syscall
        .outputs
        .iter()
        .map(|outp| outp.to_uninit_param(false, type_map))
        .collect();

    args.extend(output_args);

    args
}

fn generate_raw_through_calls(
    syscall: &Syscall,
    type_map: &TypeMap,
) -> Vec<TokenStream2> {
    // inputs
    let mut args: Vec<TokenStream2> = syscall
        .inputs
        .iter()
        .map(|inp| inp.to_raw_through_call(true, type_map))
        .collect();

    // outputs
    let output_args: Vec<TokenStream2> = syscall
        .outputs
        .iter()
        .map(|outp| outp.to_raw_through_call(false, type_map))
        .collect();

    args.extend(output_args);

    args
}

fn generate_raw_syscall_args(
    syscall: &Syscall,
    type_map: &TypeMap,
) -> Vec<TokenStream2> {
    // inputs
    let mut args: Vec<TokenStream2> = syscall
        .inputs
        .iter()
        .map(|inp| inp.to_raw_param(true, type_map))
        .collect();

    // outputs
    let output_args: Vec<TokenStream2> = syscall
        .outputs
        .iter()
        .map(|outp| outp.to_raw_param(false, type_map))
        .collect();

    args.extend(output_args);

    args
}

fn generate_word_args(
    syscall: &Syscall,
    type_map: &TypeMap,
    syscall_input_count: usize,
) -> Vec<TokenStream2> {
    // inputs
    let mut word_args: Vec<TokenStream2> = syscall
        .inputs
        .iter()
        .flat_map(|inp| inp.to_words(type_map, true))
        .collect();

    // outputs
    let output_args: Vec<TokenStream2> = syscall
        .outputs
        .iter()
        .flat_map(|outp| outp.to_words(type_map, false))
        .collect();

    word_args.extend(output_args);

    if word_args.len() > syscall_input_count {
        return vec![quote! {
            compile_error!("Too many syscall args")
        }];
    }

    word_args.resize(syscall_input_count, quote! { 0 });

    word_args
}

fn generate_syscall_uninit_decl(
    syscall: &Syscall,
    type_map: &TypeMap,
    syscall_input_count: usize,
    api_major: u32,
    doc: Option<&SyscallDoc>,
) -> TokenStream2 {
    //  pub fn uninit_SHA256(buffer : &[u8], hash : &mut MaybeUninit<SHA256Hash>) -> SyscallResult<()> {
    //
    //      // syscall will initialize outputs, if error is kNone
    //      let err: SysErr =
    //          SysErr(syscall_wrapper(SyscallNo::kSHA256.0 as SyscallWord,
    //              buffer.as_ptr() as SyscallWord,
    //              buffer.len() as SyscallWord,
    //              hash.as_mut_ptr() as SyscallWord,
    //              0,
    //              0,
    //              0));
    //
    //      if !err.is_none() {
    //          return Err(err);
    //      }
    //
    //      Ok(())
    //  }

    let return_type = syscall.return_type();
    let post_syscall = if syscall.returns {
        quote! {
            if !err.is_none() {
                return Err(err);
            }

            Ok(())
        }
    } else {
        quote! {
            unsafe {::core::hint::unreachable_unchecked()}
        }
    };

    let word_args = generate_word_args(syscall, type_map, syscall_input_count);
    let uninit_syscall_inputs =
        generate_uninit_syscall_inputs(syscall, type_map);

    let uninit_ident = format_ident!("uninit_{}", &syscall.name);
    let syscall_no = format_ident!("k{}", &syscall.name);

    // Generate documentation
    let mut doc_lines = Vec::new();

    if let Some(doc) = doc {
        add_header_sections(&mut doc_lines, syscall, doc, api_major);
        add_uninit_arguments_section(
            &mut doc_lines,
            &syscall.inputs,
            &syscall.outputs,
        );
        add_error_section(&mut doc_lines, &doc.errors);
    } else {
        panic!(
            "No documentation found for syscall `{}` in syscalls_docs.json; \
             regenerate it with scripts/generate.sh (protocol/generate_syscalls_doc.py)",
            &syscall.name
        );
    }

    let doc_comment = generate_doc_comment(&doc_lines);

    quote! {
        #doc_comment
        #[inline(always)]
        pub fn #uninit_ident(#(#uninit_syscall_inputs,)*) -> #return_type {

            // syscall will initialize outputs, if error is kNone
            let err: SysErr =
                SysErr(syscall_wrapper(SyscallNo::#syscall_no.0 as SyscallWord,
                    #(#word_args),*));

            #post_syscall
        }
    }
}

fn generate_syscall_raw_decl(
    syscall: &Syscall,
    type_map: &TypeMap,
    api_major: u32,
    doc: Option<&SyscallDoc>,
) -> TokenStream2 {
    let raw_syscall_inputs = generate_raw_syscall_args(syscall, type_map);
    let forward_args = generate_raw_through_calls(syscall, type_map);

    let uninit_ident = format_ident!("uninit_{}", &syscall.name);
    let raw_ident = format_ident!("raw_{}", &syscall.name);

    let return_type = syscall.return_type();

    // Generate documentation
    let mut doc_lines = Vec::new();
    let has_outputs = !syscall.outputs.is_empty();

    if let Some(doc) = doc {
        add_header_sections(&mut doc_lines, syscall, doc, api_major);
        add_raw_arguments_section(
            &mut doc_lines,
            &syscall.inputs,
            &syscall.outputs,
        );

        // Add note about raw variant
        if has_outputs {
            doc_lines.push(format!(
                "This is the `raw_{}` variant that wraps `uninit_{}`.",
                &syscall.name, &syscall.name
            ));
            doc_lines.push(format!("It converts regular output types to `MaybeUninit` and calls [`uninit_{}`](uninit_{}).", &syscall.name, &syscall.name));
        } else {
            doc_lines.push(format!(
                "This is a thin wrapper around [`uninit_{}`](uninit_{}).",
                &syscall.name, &syscall.name
            ));
        }
        doc_lines.push(String::new());

        add_error_section(&mut doc_lines, &doc.errors);
    } else {
        panic!(
            "No documentation found for syscall `{}` in syscalls_docs.json; \
             regenerate it with scripts/generate.sh (protocol/generate_syscalls_doc.py)",
            &syscall.name
        );
    }

    let doc_comment = generate_doc_comment(&doc_lines);

    quote! {
        #doc_comment
        #[inline(always)]
        pub fn #raw_ident(#(#raw_syscall_inputs,)*) -> #return_type {
            #uninit_ident(#(#forward_args,)*)
        }
    }
}

fn generate_syscall_result_decl(
    syscall: &Syscall,
    type_map: &TypeMap,
    api_major: u32,
    doc: Option<&SyscallDoc>,
) -> TokenStream2 {
    // Skip generation for syscalls with span outputs - these need pre-allocated buffers
    if syscall.outputs.iter().any(|out| out.span_argument) {
        return quote! {};
    }

    // Generate input parameters (no outputs in signature)
    let input_params: Vec<_> = syscall
        .inputs
        .iter()
        .map(|inp| inp.to_raw_param(true, type_map))
        .collect();

    // Collect output information
    let output_types: Vec<_> = syscall
        .outputs
        .iter()
        .map(|out| out.rust_type(type_map))
        .collect();
    let output_names: Vec<_> = syscall
        .outputs
        .iter()
        .map(|out| out.formatted_name())
        .collect();

    let uninit_ident = format_ident!("uninit_{}", &syscall.name);
    let result_ident = format_ident!("{}", &syscall.name);

    // Build uninit call arguments
    let uninit_call_args: Vec<_> = syscall
        .inputs
        .iter()
        .map(|inp| {
            let name = inp.formatted_name();
            quote! { #name }
        })
        .chain(output_names.iter().map(|name| {
            quote! { &mut #name }
        }))
        .collect();

    // Handle non-returning syscalls separately
    if !syscall.returns {
        let function_body = quote! {
            #uninit_ident(#(#uninit_call_args,)*);
        };

        let mut doc_lines = Vec::new();
        if let Some(doc) = doc {
            add_header_sections(&mut doc_lines, syscall, doc, api_major);
            add_arguments_section(&mut doc_lines, &syscall.inputs);
            doc_lines.push(format!(
                "This is a convenience wrapper around [`uninit_{}`](uninit_{}).",
                &syscall.name, &syscall.name
            ));
        } else {
            panic!(
                "No documentation found for syscall `{}` in syscalls_docs.json; \
             regenerate it with scripts/generate.sh (protocol/generate_syscalls_doc.py)",
                &syscall.name
            );
        }
        let doc_comment = generate_doc_comment(&doc_lines);

        return quote! {
            #doc_comment
            pub fn #result_ident(#(#input_params,)*) -> ! {
                #function_body
            }
        };
    }

    // Build return type
    let return_type = if output_types.is_empty() {
        quote! { SyscallResult<()> }
    } else if output_types.len() == 1 {
        let ty = &output_types[0];
        quote! { SyscallResult<#ty> }
    } else {
        quote! { SyscallResult<(#(#output_types,)*)> }
    };

    // Build output declarations
    let output_decls: Vec<_> = output_names
        .iter()
        .zip(output_types.iter())
        .map(|(name, ty)| {
            quote! { let mut #name = ::core::mem::MaybeUninit::<#ty>::uninit(); }
        })
        .collect();

    // Build success value
    let success_value = if output_names.is_empty() {
        quote! { Ok(()) }
    } else if output_names.len() == 1 {
        let name = &output_names[0];
        quote! { Ok(unsafe { #name.assume_init() }) }
    } else {
        quote! { Ok((#(unsafe { #output_names.assume_init() }),*)) }
    };

    let function_body = quote! {
        #(#output_decls)*
        #uninit_ident(#(#uninit_call_args,)*)?;
        #success_value
    };

    // Generate documentation
    let mut doc_lines = Vec::new();

    if let Some(doc) = doc {
        add_header_sections(&mut doc_lines, syscall, doc, api_major);
        add_arguments_section(&mut doc_lines, &syscall.inputs);
        add_outputs_section(&mut doc_lines, &syscall.outputs);

        // Add note about this being the convenient wrapper
        doc_lines.push(format!(
            "This is a convenience wrapper around [`uninit_{}`](uninit_{}) that returns the result as `SyscallResult<T>`.",
            &syscall.name, &syscall.name
        ));
        doc_lines.push(String::new());

        add_error_section(&mut doc_lines, &doc.errors);
    } else {
        panic!(
            "No documentation found for syscall `{}` in syscalls_docs.json; \
             regenerate it with scripts/generate.sh (protocol/generate_syscalls_doc.py)",
            &syscall.name
        );
    }

    let doc_comment = generate_doc_comment(&doc_lines);

    quote! {
        #doc_comment
        pub fn #result_ident(#(#input_params,)*) -> #return_type {
            #function_body
        }
    }
}

#[derive(Debug, serde::Deserialize)]
struct SyscallDoc {
    description: Vec<String>,
    errors: Vec<ErrorDoc>,
}

#[derive(Debug, serde::Deserialize)]
struct ErrorDoc {
    code: String,
    description: Vec<String>,
}

fn load_syscall_yaml(yaml_path: &Path) -> SyscallSpec {
    let content = std::fs::read_to_string(yaml_path).unwrap_or_else(|e| {
        panic!("Failed to read {}: {e}", yaml_path.display())
    });

    serde_saphyr::from_str(&content).unwrap_or_else(|e| {
        panic!("Failed to parse syscall spec {}: {e}", yaml_path.display())
    })
}

fn load_syscall_docs(docs_path: &Path) -> BTreeMap<String, SyscallDoc> {
    // Every syscall needs its documentation, so a missing or unreadable file
    // is an error here rather than at the first undocumented syscall.
    let content = std::fs::read_to_string(docs_path).unwrap_or_else(|e| {
        panic!(
            "Failed to read {}: {e}; regenerate it with scripts/generate.sh",
            docs_path.display()
        )
    });

    serde_json::from_str(&content).unwrap_or_else(|e| {
        panic!(
            "Failed to parse syscall docs {}: {e}; regenerate it with \
             scripts/generate.sh",
            docs_path.display()
        )
    })
}

fn generate_doc_comment(lines: &[String]) -> TokenStream2 {
    if lines.is_empty() {
        return quote! {};
    }

    let doc_lines: Vec<TokenStream2> = lines
        .iter()
        .map(|line| {
            quote! {
                #[doc = #line]
            }
        })
        .collect();

    quote! {
        #(#doc_lines)*
    }
}

/// The rustdoc warning box put at the top of everything generated for an
/// experimental syscall. It restates the rule in syscalls.yaml.
///
/// The box is a single line of HTML rather than markdown inside a `<div>`:
/// rustdoc takes an item's summary in a module listing from the first block
/// of its docs, and a `<div>` whose content is in later blocks leaves that
/// summary an empty, unclosed box.
fn experimental_warning_lines(syscall: &Syscall) -> Vec<String> {
    vec![
        format!(
            "<div class=\"warning\"><strong>Experimental syscall.</strong> \
             <code>{}</code> is outside the syscall API's compatibility \
             contract: it may change or be removed in any release, and a \
             chain may refuse to offer it.</div>",
            syscall.name
        ),
        String::new(),
    ]
}

/// The syscall API version that introduced the syscall. A major bump resets
/// every surviving syscall's `since_minor` to 0, so the current major is
/// always the right one to pair it with.
fn since_line(syscall: &Syscall, api_major: u32) -> String {
    format!("Since syscall API {api_major}.{}.", syscall.since_minor)
}

/// The top of every generated function's docs: the experimental warning if
/// the spec marks the syscall experimental, its description, and the API
/// version that introduced it.
fn add_header_sections(
    doc_lines: &mut Vec<String>,
    syscall: &Syscall,
    doc: &SyscallDoc,
    api_major: u32,
) {
    if syscall.experimental {
        doc_lines.extend(experimental_warning_lines(syscall));
    }
    add_description_section(doc_lines, doc);
    doc_lines.push(since_line(syscall, api_major));
    doc_lines.push(String::new());
}

fn add_description_section(doc_lines: &mut Vec<String>, doc: &SyscallDoc) {
    if !doc.description.is_empty() {
        for (para_idx, paragraph) in doc.description.iter().enumerate() {
            // Split each paragraph on newlines to get individual lines
            for line in paragraph.split('\n') {
                let trimmed = line.trim_end();
                if !trimmed.is_empty() {
                    doc_lines.push(trimmed.to_string());
                }
            }

            // Add blank line between paragraphs (but not after the last one)
            if para_idx < doc.description.len() - 1 {
                doc_lines.push(String::new());
            }
        }
        doc_lines.push(String::new());
    }
}

fn add_arguments_section(doc_lines: &mut Vec<String>, inputs: &[Arg]) {
    if !inputs.is_empty() {
        doc_lines.push("## Arguments".to_string());
        doc_lines.push(String::new());
        for input in inputs {
            doc_lines.push(format!("- `{}`", input.name));
        }
        doc_lines.push(String::new());
    }
}

fn add_outputs_section(doc_lines: &mut Vec<String>, outputs: &[Arg]) {
    if !outputs.is_empty() {
        doc_lines.push("## Outputs".to_string());
        doc_lines.push(String::new());
        for output in outputs {
            doc_lines.push(format!("- `{}`", output.name));
        }
        doc_lines.push(String::new());
    }
}

fn add_error_section(doc_lines: &mut Vec<String>, errors: &[ErrorDoc]) {
    if !errors.is_empty() {
        doc_lines.push("## Errors".to_string());
        doc_lines.push(String::new());
        for error in errors {
            doc_lines.push(format!("- **{}**:", error.code));
            // Indent every line of the description, including lines inside a
            // multi-line entry, so all of it belongs to the error's list item:
            // a paragraph continues the item rather than lazily (clippy's
            // doc_lazy_continuation), and a list nests under the error code
            // rather than continuing the list of errors.
            doc_lines.extend(error.description.iter().map(|entry| {
                entry
                    .split('\n')
                    .map(|line| {
                        if line.is_empty() {
                            String::new()
                        } else {
                            format!("  {line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }));
            doc_lines.push(String::new());
        }
    }
}

fn add_uninit_arguments_section(
    doc_lines: &mut Vec<String>,
    inputs: &[Arg],
    outputs: &[Arg],
) {
    doc_lines.push("## Arguments".to_string());
    doc_lines.push(String::new());

    // Inputs subsection
    doc_lines.push("### Inputs".to_string());
    if !inputs.is_empty() {
        for input in inputs {
            doc_lines.push(format!("- `{}`", input.name));
        }
    } else {
        doc_lines.push("- None".to_string());
    }
    doc_lines.push(String::new());

    // Outputs subsection
    doc_lines.push("### Outputs".to_string());
    if !outputs.is_empty() {
        doc_lines.push("The following parameters use `MaybeUninit` types and are written by the syscall only if it returns `kSyscallErrorCodeNone`. A fixed-size output is then fully initialized; a span output has only its first `min(len, written_len)` bytes initialized:".to_string());
        for output in outputs {
            doc_lines.push(format!("- `{}`", output.name));
        }
    } else {
        doc_lines.push("- None".to_string());
    }
    doc_lines.push(String::new());
}

fn add_raw_arguments_section(
    doc_lines: &mut Vec<String>,
    inputs: &[Arg],
    outputs: &[Arg],
) {
    doc_lines.push("## Arguments".to_string());
    doc_lines.push(String::new());

    // Inputs subsection
    doc_lines.push("### Inputs".to_string());
    if !inputs.is_empty() {
        for input in inputs {
            doc_lines.push(format!("- `{}`", input.name));
        }
    } else {
        doc_lines.push("- None".to_string());
    }
    doc_lines.push(String::new());

    // Outputs subsection
    doc_lines.push("### Outputs".to_string());
    if !outputs.is_empty() {
        doc_lines.push("The following parameters are written by the syscall only if it returns `kSyscallErrorCodeNone`. A span output then has only its first `min(len, written_len)` bytes written:".to_string());
        for output in outputs {
            doc_lines.push(format!("- `{}`", output.name));
        }
    } else {
        doc_lines.push("- None".to_string());
    }
    doc_lines.push(String::new());
}

/// Fails fast, naming the syscall and arg, when an arg can never be
/// lowered. The later per-arg panics cannot see the enclosing syscall,
/// so this pass turns spec mistakes into a diagnostic that names both.
fn validate_spec_args(spec: &SyscallSpec, file_path: &str) {
    for syscall in &spec.syscalls {
        let args = syscall
            .inputs
            .iter()
            .map(|arg| ("input", arg))
            .chain(syscall.outputs.iter().map(|arg| ("output", arg)));
        for (kind, arg) in args {
            if !arg.is_span_argument() && arg.typename.is_none() {
                panic!(
                    "in {file_path}: syscall `{}` {kind}: {}",
                    syscall.name,
                    arg.unknown_type_message()
                );
            }
        }
    }
}

/// The two generated modules, ready to write.
pub struct Generated {
    /// `syscalls/generated.rs`: the bindings, a module that thruput-xdr's
    /// `syscalls` module declares and re-exports.
    pub decls: String,
    /// `syscall_numbers.rs`: thruput-xdr's whole `syscall_numbers` module.
    pub numbers: String,
}

/// Generates both sources from the syscall spec at `yaml_path` and the docs
/// JSON at `docs_path`, both of which scripts/generate.sh writes from the
/// protocol submodule.
pub fn generate(yaml_path: &Path, docs_path: &Path) -> Generated {
    let spec = load_syscall_yaml(yaml_path);
    validate_spec_args(&spec, &yaml_path.display().to_string());
    let docs = load_syscall_docs(docs_path);

    Generated {
        decls: render(syscall_decls(&spec, &docs), "syscalls/generated.rs"),
        numbers: render(syscall_numbers(&spec), "syscall_numbers.rs"),
    }
}

/// Prints `tokens` as a module's source file. thruput-xdr compiles that file,
/// so it must hold exactly the attributes and items `tokens` holds: the
/// printed file is parsed back and compared with `tokens`, and a mismatch is
/// a bug in the printer, not in the spec.
fn render(tokens: TokenStream2, name: &str) -> String {
    let file: syn::File = syn::parse2(tokens).unwrap_or_else(|e| {
        panic!("{name}: the generated tokens are not a source file: {e}")
    });
    let text = prettyplease::unparse(&file);
    let reparsed: syn::File = syn::parse_str(&text).unwrap_or_else(|e| {
        panic!("{name}: the printed source does not parse: {e}")
    });

    let mut expected = file;
    let mut printed = reparsed;
    Normalize.visit_file_mut(&mut expected);
    Normalize.visit_file_mut(&mut printed);
    assert!(
        printed.attrs == expected.attrs,
        "{name}: the module attributes do not round-trip through the printer"
    );
    assert_eq!(
        printed.items.len(),
        expected.items.len(),
        "{name}: the printed source has a different number of items"
    );
    for (i, (p, e)) in printed.items.iter().zip(&expected.items).enumerate() {
        assert!(
            p == e,
            "{name}: item {i} does not round-trip through the printer:\n\
             printed:   {}\n\
             generated: {}",
            p.to_token_stream(),
            e.to_token_stream(),
        );
    }

    format!(
        "// @generated by thruput-xdr-syscall-gen from syscalls.yaml and\n\
         // syscalls_docs.json. Do not edit: run scripts/generate.sh.\n\n{text}"
    )
}

/// Removes what only the printer's layout decides, so that a printed file can
/// be compared with the tokens it came from: the trailing comma prettyplease
/// adds wherever it breaks a list over several lines (or drops where it does
/// not), and the spelling of string literals (`///` docs reparse as `"..."`
/// where `quote!` wrote `r"..."`). A one-element tuple keeps its comma, which
/// is what makes it a tuple, and a string literal keeps its value.
struct Normalize;

fn drop_trailing<T, P: Default>(list: &mut Punctuated<T, P>) {
    *list = std::mem::take(list).into_iter().collect();
}

impl VisitMut for Normalize {
    fn visit_angle_bracketed_generic_arguments_mut(
        &mut self,
        node: &mut syn::AngleBracketedGenericArguments,
    ) {
        drop_trailing(&mut node.args);
        visit_mut::visit_angle_bracketed_generic_arguments_mut(self, node);
    }

    fn visit_arm_mut(&mut self, node: &mut syn::Arm) {
        node.comma = None;
        visit_mut::visit_arm_mut(self, node);
    }

    fn visit_expr_array_mut(&mut self, node: &mut syn::ExprArray) {
        drop_trailing(&mut node.elems);
        visit_mut::visit_expr_array_mut(self, node);
    }

    fn visit_expr_call_mut(&mut self, node: &mut syn::ExprCall) {
        drop_trailing(&mut node.args);
        visit_mut::visit_expr_call_mut(self, node);
    }

    fn visit_expr_method_call_mut(&mut self, node: &mut syn::ExprMethodCall) {
        drop_trailing(&mut node.args);
        visit_mut::visit_expr_method_call_mut(self, node);
    }

    fn visit_expr_struct_mut(&mut self, node: &mut syn::ExprStruct) {
        drop_trailing(&mut node.fields);
        visit_mut::visit_expr_struct_mut(self, node);
    }

    fn visit_expr_tuple_mut(&mut self, node: &mut syn::ExprTuple) {
        if node.elems.len() > 1 {
            drop_trailing(&mut node.elems);
        }
        visit_mut::visit_expr_tuple_mut(self, node);
    }

    fn visit_fields_named_mut(&mut self, node: &mut syn::FieldsNamed) {
        drop_trailing(&mut node.named);
        visit_mut::visit_fields_named_mut(self, node);
    }

    fn visit_fields_unnamed_mut(&mut self, node: &mut syn::FieldsUnnamed) {
        drop_trailing(&mut node.unnamed);
        visit_mut::visit_fields_unnamed_mut(self, node);
    }

    fn visit_lit_str_mut(&mut self, node: &mut syn::LitStr) {
        *node = syn::LitStr::new(&node.value(), node.span());
    }

    fn visit_generics_mut(&mut self, node: &mut syn::Generics) {
        drop_trailing(&mut node.params);
        visit_mut::visit_generics_mut(self, node);
    }

    fn visit_item_enum_mut(&mut self, node: &mut syn::ItemEnum) {
        drop_trailing(&mut node.variants);
        visit_mut::visit_item_enum_mut(self, node);
    }

    fn visit_pat_tuple_mut(&mut self, node: &mut syn::PatTuple) {
        if node.elems.len() > 1 {
            drop_trailing(&mut node.elems);
        }
        visit_mut::visit_pat_tuple_mut(self, node);
    }

    fn visit_pat_tuple_struct_mut(&mut self, node: &mut syn::PatTupleStruct) {
        drop_trailing(&mut node.elems);
        visit_mut::visit_pat_tuple_struct_mut(self, node);
    }

    fn visit_signature_mut(&mut self, node: &mut syn::Signature) {
        drop_trailing(&mut node.inputs);
        visit_mut::visit_signature_mut(self, node);
    }

    fn visit_type_tuple_mut(&mut self, node: &mut syn::TypeTuple) {
        if node.elems.len() > 1 {
            drop_trailing(&mut node.elems);
        }
        visit_mut::visit_type_tuple_mut(self, node);
    }
}

fn syscall_decls(
    spec: &SyscallSpec,
    docs: &BTreeMap<String, SyscallDoc>,
) -> TokenStream2 {
    let type_map = spec.get_type_map();
    let api_major = spec.syscall_api_version.major;

    let decls = spec.syscalls.iter().map(|func| {
        let doc = docs.get(&func.name);
        let uninit = generate_syscall_uninit_decl(
            func,
            &type_map,
            spec.syscall_input_count,
            api_major,
            doc,
        );
        let raw = generate_syscall_raw_decl(func, &type_map, api_major, doc);
        let result =
            generate_syscall_result_decl(func, &type_map, api_major, doc);
        quote! {
            #uninit
            #raw
            #result
        }
    });

    // `use super::*` takes the parent `syscalls` module's imports:
    // thruput-xdr's types, `SyscallResult`, `SyscallWord` and
    // `syscall_wrapper`.
    quote! {
        #![allow(
            unused_variables,
            reason = "a syscall that does not return still binds its error code"
        )]
        #![allow(
            rustdoc::redundant_explicit_links,
            reason = "the docs link each binding's uninit_ and raw_ variants with an explicit target"
        )]

        use super::*;

        #(#decls)*
    }
}

fn generate_syscall_no_line(
    syscall: &Syscall,
    api_major: u32,
) -> TokenStream2 {
    let name = format_ident!("k{}", &syscall.name);
    let num = syscall.number;

    let mut doc_lines = Vec::new();
    if syscall.experimental {
        doc_lines.extend(experimental_warning_lines(syscall));
    }
    doc_lines.push(format!(
        "The number of the `{}` syscall. {}",
        syscall.name,
        since_line(syscall, api_major)
    ));
    let doc_comment = generate_doc_comment(&doc_lines);

    quote! {
        #doc_comment
        pub const #name: Self = Self(#num as u32);
    }
}

fn generate_syscall_no_display_line(syscall: &Syscall) -> TokenStream2 {
    let name = syscall.name.as_str();
    let num: u32 = syscall.number.try_into().unwrap_or_else(|_| {
        panic!(
            "syscall `{}` has negative number {}; syscall numbers must fit in u32",
            syscall.name, syscall.number
        )
    });
    quote! {
        #num => Some(#name),
    }
}

fn syscall_numbers(spec: &SyscallSpec) -> TokenStream2 {
    let ApiVersion { major, minor } = spec.syscall_api_version;

    let lines = spec
        .syscalls
        .iter()
        .map(|syscall| generate_syscall_no_line(syscall, major));
    let display_lines =
        spec.syscalls.iter().map(generate_syscall_no_display_line);

    for syscall in &spec.syscalls {
        assert!(
            syscall.since_minor <= minor,
            "syscall `{}` has since_minor {}, later than the API minor {minor}",
            syscall.name,
            syscall.since_minor
        );
    }
    let since_lines = spec.syscalls.iter().map(|syscall| {
        let name = format_ident!("k{}", &syscall.name);
        let since = syscall.since_minor;
        quote! { Self::#name => Some(#since), }
    });
    let experimental = spec
        .syscalls
        .iter()
        .filter(|syscall| syscall.experimental)
        .map(|syscall| format_ident!("k{}", &syscall.name));

    quote! {
        #![allow(
            non_upper_case_globals,
            reason = "the constants take the syscall spec's names, such as kSHA256"
        )]
        #![allow(
            clippy::match_like_matches_macro,
            reason = "is_experimental matches one arm per experimental syscall"
        )]

        /// Syscall numbers identifying each system call.
        /// Generated from the syscalls.yaml specification.
        #[cfg_attr(feature = "serde", derive(::serde::Serialize, ::serde::Deserialize))]
        #[cfg_attr(feature = "serde", serde(transparent))]
        #[cfg_attr(feature = "xdrs", derive(xdrs::ReadXDR, xdrs::WriteXDR, xdrs::ConstWriteXDR, xdrs::ConstXDRSize))]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[derive(Eq,PartialEq,Ord,PartialOrd,Copy,Debug,Clone,Hash)]
        #[repr(transparent)]
        pub struct SyscallNo(pub u32);

        // Lets XDR unions switch on a syscall number, as transaction traces do.
        #[cfg(feature = "xdrs")]
        impl xdrs::XDRDiscriminant for SyscallNo {
            const ENCODING: xdrs::DiscriminantEncoding = xdrs::DiscriminantEncoding::Unsigned;
            fn discriminant(&self) -> i32 {
                self.0 as i32
            }
            fn from_discriminant(d: i32) -> Self {
                Self(d as u32)
            }
        }

        impl From<i32> for SyscallNo {
            fn from(value: i32) -> Self {
                Self(value as u32)
            }
        }

        impl SyscallNo {
            #(#lines)*

            /// The minor version of the syscall API that introduced this
            /// syscall, or `None` for a number this version does not define.
            ///
            /// A guest that makes only syscalls with `since_minor() <= n`
            /// runs on any host implementing
            /// [`SYSCALL_API_MAJOR`]`.h` with `h >= n`.
            pub const fn since_minor(self) -> Option<u32> {
                match self {
                    #(#since_lines)*
                    _ => None,
                }
            }

            /// Whether this syscall is outside the API's compatibility
            /// contract: it may change or be removed in any release.
            pub const fn is_experimental(self) -> bool {
                match self {
                    #(Self::#experimental => true,)*
                    _ => false,
                }
            }
        }

        /// Major version of the syscall API these bindings were generated
        /// from. It changes when anything a guest can observe changes other
        /// than by adding a syscall.
        pub const SYSCALL_API_MAJOR: u32 = #major;

        /// Minor version of the syscall API these bindings were generated
        /// from. It rises by one whenever syscalls are added.
        pub const SYSCALL_API_MINOR: u32 = #minor;

        #[cfg(feature = "std")]
        const _: () = {
            use core::fmt::{self, Display};

            impl Display for SyscallNo {
                fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    let name = match self.0 {
                        #(#display_lines)*
                        _ => None,
                    };

                    if let Some(name) = name {
                        write!(f, "{}", name)
                    } else {
                        write!(f, "#{}", self.0)
                    }
                }
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"
syscall_api_version:
  major: 3
  minor: 2
syscall_input_count: 7
type_mappings: []
syscalls:
  - name: "Stable"
    number: 0
    since_minor: 0
    inputs:
      - name: "buffer"
        span_argument: true
    outputs:
      - name: "value"
        typename: "u32"
  - name: "Unstable"
    number: 1
    since_minor: 2
    experimental: true
    inputs:
      - name: "buffer"
        span_argument: true
    outputs:
      - name: "value"
        typename: "u32"
"#;

    // Neither description starts with "Experimental": the warning has to
    // come from the spec's flag. The stable one says it, to show that the
    // text does not produce a warning either.
    const DOCS: &str = r#"{
  "Stable": {
    "description": ["Experimental-sounding, but stable."],
    "errors": []
  },
  "Unstable": {
    "description": ["Does something."],
    "errors": []
  }
}"#;

    fn spec() -> SyscallSpec {
        serde_saphyr::from_str(SPEC).unwrap()
    }

    /// The committed sources are what the committed spec and docs generate,
    /// so a hand edit to either, or a spec change committed without
    /// regenerating, fails here. scripts/generate.sh --check covers this
    /// too, but it needs the protocol submodule, and CI runs it only for
    /// branches of this repository.
    #[test]
    fn committed_sources_are_current() {
        let xdr = Path::new(env!("CARGO_MANIFEST_DIR")).join("../thruput-xdr");
        let generated = generate(
            &xdr.join("src/syscalls.yaml"),
            &xdr.join("syscalls_docs.json"),
        );
        for (name, text) in [
            ("src/syscalls/generated.rs", &generated.decls),
            ("src/syscall_numbers.rs", &generated.numbers),
        ] {
            let committed = std::fs::read_to_string(xdr.join(name))
                .unwrap_or_else(|e| panic!("reading thruput-xdr/{name}: {e}"));
            assert!(
                committed == *text,
                "thruput-xdr/{name} is out of date: run scripts/generate.sh"
            );
        }
    }

    /// The rustdoc of `item`, one line per `#[doc]` attribute.
    fn doc_of(attrs: &[syn::Attribute]) -> Vec<String> {
        attrs
            .iter()
            .filter(|attr| attr.path().is_ident("doc"))
            .map(|attr| {
                let syn::Meta::NameValue(meta) = &attr.meta else {
                    panic!("unexpected doc attribute");
                };
                let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(line),
                    ..
                }) = &meta.value
                else {
                    panic!("unexpected doc attribute value");
                };
                line.value()
            })
            .collect()
    }

    fn assert_warned(name: &str, doc: &[String]) {
        // The whole box is the first line, so that it is also the item's
        // summary in a module listing.
        let warning = &doc[0];
        assert!(
            warning.starts_with(
                "<div class=\"warning\"><strong>Experimental syscall.</strong>"
            ),
            "`{name}` docs do not start with the warning: {warning}"
        );
        assert!(warning.ends_with("</div>"), "`{name}`: {warning}");
        for rule in [
            "outside the syscall API's compatibility contract",
            "may change or be removed in any release",
            "a chain may refuse to offer it",
        ] {
            assert!(warning.contains(rule), "`{name}` warning lacks: {rule}");
        }
        assert_eq!(doc[1], "", "`{name}`: no blank line after the warning");
    }

    fn assert_not_warned(name: &str, doc: &[String]) {
        let text = doc.join("\n");
        assert!(!text.contains("class=\"warning\""), "`{name}`: {text}");
        assert!(!text.contains("Experimental syscall"), "`{name}`: {text}");
    }

    #[test]
    fn experimental_functions_carry_warning() {
        let spec = spec();
        let docs = serde_json::from_str(DOCS).unwrap();
        let file: syn::File =
            syn::parse2(syscall_decls(&spec, &docs)).unwrap();

        let mut seen = Vec::new();
        for item in &file.items {
            let func = match item {
                syn::Item::Fn(func) => func,
                // The module's `use super::*`.
                syn::Item::Use(_) => continue,
                _ => panic!("unexpected item"),
            };
            let name = func.sig.ident.to_string();
            let doc = doc_of(&func.attrs);
            if name.ends_with("Unstable") {
                assert_warned(&name, &doc);
                assert!(doc.contains(&"Since syscall API 3.2.".to_string()));
            } else {
                assert_not_warned(&name, &doc);
                assert!(doc.contains(&"Since syscall API 3.0.".to_string()));
            }
            seen.push(name);
        }
        assert_eq!(
            seen,
            [
                "uninit_Stable",
                "raw_Stable",
                "Stable",
                "uninit_Unstable",
                "raw_Unstable",
                "Unstable"
            ]
        );
    }

    #[test]
    fn experimental_syscall_numbers_carry_warning() {
        let file: syn::File = syn::parse2(syscall_numbers(&spec())).unwrap();

        let consts: Vec<_> = file
            .items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Impl(imp) if imp.trait_.is_none() => Some(imp),
                _ => None,
            })
            .flat_map(|imp| &imp.items)
            .filter_map(|item| match item {
                syn::ImplItem::Const(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(consts.len(), 2);

        for c in consts {
            let name = c.ident.to_string();
            let doc = doc_of(&c.attrs);
            match name.as_str() {
                "kStable" => {
                    assert_not_warned(&name, &doc);
                    assert!(doc[0].ends_with("Since syscall API 3.0."));
                }
                "kUnstable" => {
                    assert_warned(&name, &doc);
                    assert!(doc[2].ends_with("Since syscall API 3.2."));
                }
                other => panic!("unexpected constant `{other}`"),
            }
        }
    }

    /// The spec the bindings are generated from: whatever it marks
    /// experimental is warned about, and nothing else is.
    #[test]
    fn shipped_spec_warns_exactly_for_experimental_syscalls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../thruput-xdr");
        let spec: SyscallSpec = serde_saphyr::from_str(
            &std::fs::read_to_string(root.join("src/syscalls.yaml")).unwrap(),
        )
        .unwrap();
        let docs = serde_json::from_str(
            &std::fs::read_to_string(root.join("syscalls_docs.json")).unwrap(),
        )
        .unwrap();
        let file: syn::File =
            syn::parse2(syscall_decls(&spec, &docs)).unwrap();

        assert!(spec.syscalls.iter().any(|syscall| syscall.experimental));
        let mut checked = 0;
        for item in &file.items {
            let func = match item {
                syn::Item::Fn(func) => func,
                // The module's `use super::*`.
                syn::Item::Use(_) => continue,
                _ => panic!("unexpected item"),
            };
            let name = func.sig.ident.to_string();
            let base = name
                .strip_prefix("uninit_")
                .or_else(|| name.strip_prefix("raw_"))
                .unwrap_or(&name);
            let syscall = spec
                .syscalls
                .iter()
                .find(|syscall| syscall.name == base)
                .unwrap_or_else(|| panic!("no syscall for `{name}`"));
            let doc = doc_of(&func.attrs);
            if syscall.experimental {
                assert_warned(&name, &doc);
            } else {
                assert_not_warned(&name, &doc);
            }
            checked += 1;
        }
        assert!(checked >= 2 * spec.syscalls.len());
    }
}
