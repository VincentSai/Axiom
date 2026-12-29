//! Extraction of structured implementation tasks from Axiom holes.

use std::collections::{HashMap, HashSet, VecDeque};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, TypeEnv,
    UnaryOperator, VariantDef,
};
use axiom_parser::{parse_module, ParseError};
use serde::{Deserialize, Serialize};

const HOLE_TASK_SCHEMA: &str = "https://axiom-lang.org/schemas/hole-task.json";
const MAX_DOC_COMMENT_CHARS: usize = 1200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoleParameter {
    pub name: String,
    pub r#type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contracts {
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeInvariantContext {
    pub type_name: String,
    pub invariants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhostHelperContext {
    pub name: String,
    pub signature: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeDefinitionContext {
    pub name: String,
    pub kind: String,
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectSignatureContext {
    pub effect_name: String,
    pub operations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperFunctionContext {
    pub name: String,
    pub signature: String,
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoleTask {
    #[serde(rename = "$schema")]
    pub schema: String,
    pub hole_id: String,
    pub target_function: String,
    pub parameters: Vec<HoleParameter>,
    pub return_type: String,
    pub allowed_effects: Vec<String>,
    pub contracts: Contracts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_invariants: Vec<TypeInvariantContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ghost_helpers: Vec<GhostHelperContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_definitions: Vec<TypeDefinitionContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_signatures: Vec<EffectSignatureContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_helpers: Vec<HelperFunctionContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_bindings: Vec<HoleParameter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_comment: Option<String>,
}

impl HoleTask {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("HoleTask serialization cannot fail")
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("HoleTask serialization cannot fail")
    }
}

struct HoleOccurrence<'a> {
    hole_id: &'a str,
    local_bindings: Vec<HoleParameter>,
}

pub fn extract_holes(module: &Module) -> Vec<HoleTask> {
    extract_holes_internal(module, None)
}

pub fn extract_holes_with_sources(
    module: &Module,
    sources: &[(&str, Option<&str>)],
) -> Vec<HoleTask> {
    let mut doc_comments: HashMap<String, String> = HashMap::new();
    for &(source, prefix) in sources {
        let file_docs = extract_function_doc_comments(source);
        match prefix {
            Some(prefix) => {
                for (name, doc) in file_docs {
                    doc_comments.insert(format!("{prefix}__{name}"), doc.clone());
                    doc_comments.entry(name).or_insert(doc);
                }
            }
            None => {
                for (name, doc) in file_docs {
                    doc_comments.insert(name, doc);
                }
            }
        }
    }
    extract_holes_internal(module, Some(&doc_comments))
}

pub fn extract_holes_from_source(source: &str) -> Result<Vec<HoleTask>, ParseError> {
    parse_module(source).map(|module| extract_holes_with_sources(&module, &[(source, None)]))
}

fn extract_holes_internal(
    module: &Module,
    doc_comments: Option<&HashMap<String, String>>,
) -> Vec<HoleTask> {
    module
        .functions
        .iter()
        .flat_map(|function| {
            let mut occurrences = Vec::new();
            let mut env = TypeEnv::new(module, Some(function));
            let mut scopes: Vec<Vec<HoleParameter>> = vec![Vec::new()];
            collect_hole_occurrences(
                module,
                &function.body,
                &mut env,
                &mut scopes,
                &mut occurrences,
            );
            let doc_comment = doc_comments.and_then(|docs| docs.get(&function.name).cloned());
            occurrences
                .into_iter()
                .map(|occ| {
                    build_task(
                        module,
                        function,
                        occ.hole_id,
                        occ.local_bindings,
                        doc_comment.clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn extract_function_doc_comments(source: &str) -> HashMap<String, String> {
    let mut file_top_lines: Vec<String> = Vec::new();
    let mut file_top_started = false;
    let mut file_top_done = false;
    let mut pending_comments: Vec<String> = Vec::new();
    let mut direct_docs: HashMap<String, String> = HashMap::new();
    let mut fn_names: Vec<String> = Vec::new();
    let mut in_block_comment = false;
    let mut brace_depth: usize = 0;

    for line in source.lines() {
        let mut current = line;
        loop {
            if in_block_comment {
                if let Some((inner, after)) = current.split_once("*/") {
                    let cleaned = strip_block_interior(inner);
                    if !file_top_done {
                        file_top_started = true;
                        file_top_lines.push(cleaned.to_string());
                    }
                    pending_comments.push(cleaned.to_string());
                    in_block_comment = false;
                    let after_trimmed = after.trim();
                    if after_trimmed.is_empty() {
                        break;
                    }
                    current = after_trimmed;
                    continue;
                } else {
                    let cleaned = strip_block_interior(current);
                    if !file_top_done {
                        file_top_started = true;
                        file_top_lines.push(cleaned.to_string());
                    }
                    pending_comments.push(cleaned.to_string());
                    break;
                }
            }

            let trimmed = current.trim();
            if trimmed.is_empty() {
                if file_top_started && !file_top_done {
                    file_top_done = true;
                }
                pending_comments.clear();
                break;
            }

            if let Some(comment) = strip_line_comment(trimmed) {
                if !file_top_done {
                    file_top_started = true;
                    file_top_lines.push(comment.to_string());
                }
                pending_comments.push(comment.to_string());
                break;
            }

            if let Some(after_open) = trimmed.strip_prefix("/*") {
                let rest = if after_open.starts_with('*') && !after_open.starts_with("*/") {
                    after_open.strip_prefix('*').unwrap_or(after_open)
                } else {
                    after_open
                };
                if let Some((inner, after)) = rest.split_once("*/") {
                    let cleaned = inner.strip_prefix(' ').unwrap_or(inner).trim_end();
                    if !file_top_done {
                        file_top_started = true;
                        file_top_lines.push(cleaned.to_string());
                    }
                    pending_comments.push(cleaned.to_string());
                    let after_trimmed = after.trim();
                    if after_trimmed.is_empty() {
                        break;
                    }
                    current = after_trimmed;
                    continue;
                } else {
                    in_block_comment = true;
                    let cleaned = rest.strip_prefix(' ').unwrap_or(rest).trim_end();
                    if !file_top_done {
                        file_top_started = true;
                        file_top_lines.push(cleaned.to_string());
                    }
                    pending_comments.push(cleaned.to_string());
                    break;
                }
            }

            file_top_done = true;
            if brace_depth == 0 {
                if let Some(fn_name) = parse_fn_decl_name(trimmed) {
                    if let Some(doc) = clean_doc_comment(&pending_comments) {
                        direct_docs.insert(fn_name.clone(), doc);
                    }
                    if !fn_names.contains(&fn_name) {
                        fn_names.push(fn_name);
                    }
                }
            }
            pending_comments.clear();
            update_brace_depth_and_block_comment(trimmed, &mut brace_depth, &mut in_block_comment);
            break;
        }
    }

    let file_top_doc = clean_doc_comment(&file_top_lines);
    let mut result = HashMap::new();
    for fn_name in fn_names {
        if let Some(direct) = direct_docs.remove(&fn_name) {
            result.insert(fn_name, direct);
        } else if let Some(top) = &file_top_doc {
            result.insert(fn_name, top.clone());
        }
    }
    result
}

fn strip_line_comment(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("///") {
        Some(rest.strip_prefix(' ').unwrap_or(rest).trim_end())
    } else if let Some(rest) = trimmed.strip_prefix("//") {
        Some(rest.strip_prefix(' ').unwrap_or(rest).trim_end())
    } else {
        None
    }
}

fn strip_block_interior(line: &str) -> &str {
    let trimmed = line.trim_start();
    let without_star = if let Some(rest) = trimmed.strip_prefix('*') {
        rest.strip_prefix(' ').unwrap_or(rest)
    } else {
        trimmed
    };
    without_star.trim_end()
}

fn is_decorative_separator(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.chars().all(|c| matches!(c, '=' | '-' | '*'))
}

fn clean_doc_comment(raw_lines: &[String]) -> Option<String> {
    let mut lines: Vec<&str> = raw_lines
        .iter()
        .map(String::as_str)
        .filter(|line| !is_decorative_separator(line))
        .collect();

    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }

    let joined = lines.join("\n");
    if joined.chars().count() > MAX_DOC_COMMENT_CHARS {
        let mut truncated: String = joined.chars().take(MAX_DOC_COMMENT_CHARS - 3).collect();
        let trimmed_len = truncated.trim_end().len();
        truncated.truncate(trimmed_len);
        truncated.push_str("...");
        Some(truncated)
    } else {
        Some(joined)
    }
}

fn parse_fn_decl_name(trimmed: &str) -> Option<String> {
    let rest = trimmed
        .strip_prefix("pub")
        .and_then(|s| s.strip_prefix(char::is_whitespace))
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let rest = rest.strip_prefix("fn")?;
    let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let name_len = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(char::len_utf8)
        .sum::<usize>();
    if name_len == 0 {
        return None;
    }
    let name = &rest[..name_len];
    let after = rest[name_len..].trim_start();
    if after.starts_with('(') {
        Some(name.to_string())
    } else {
        None
    }
}

fn update_brace_depth_and_block_comment(
    line: &str,
    brace_depth: &mut usize,
    in_block_comment: &mut bool,
) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        if *in_block_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if bytes[i] == b'\\' {
                escaped = true;
            } else if bytes[i] == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        match bytes[i] {
            b'"' => in_string = true,
            b'{' => *brace_depth += 1,
            b'}' => *brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
}

fn build_task(
    module: &Module,
    function: &FunctionDecl,
    hole_id: &str,
    local_bindings: Vec<HoleParameter>,
    doc_comment: Option<String>,
) -> HoleTask {
    let (type_invariants, invariant_exprs) = collect_type_invariants(module, function);
    let (ghost_helpers, ghost_decls) = collect_ghost_helpers(module, function, &invariant_exprs);
    let (mut type_definitions, mut emitted_types, mut seen_candidates) =
        collect_type_definitions(module, function, &invariant_exprs, &local_bindings);
    let mut reachable_custom_types = emitted_types.clone();
    let mut extra_type_names = Vec::new();
    for param in &function.params {
        collect_custom_type_names(&param.ty, &mut HashSet::new(), &mut extra_type_names);
    }
    collect_custom_type_names(
        &function.return_type,
        &mut HashSet::new(),
        &mut extra_type_names,
    );
    for binding in &local_bindings {
        let mut raw_names = Vec::new();
        collect_type_names_from_raw(&binding.r#type, &mut HashSet::new(), &mut raw_names);
        for name in raw_names {
            if !is_builtin_type_name(&name) {
                extra_type_names.push(name);
            }
        }
    }
    reachable_custom_types.extend(extra_type_names);

    let effect_signatures = collect_effect_signatures(module, function);
    let (available_helpers, retained_helper_decls) = collect_available_helpers(
        module,
        function,
        &invariant_exprs,
        &ghost_decls,
        &reachable_custom_types,
    );
    expand_type_definitions_from_helpers(
        module,
        &retained_helper_decls,
        &mut seen_candidates,
        &mut emitted_types,
        &mut type_definitions,
    );
    HoleTask {
        schema: HOLE_TASK_SCHEMA.into(),
        hole_id: hole_id.into(),
        target_function: function.name.clone(),
        parameters: function
            .params
            .iter()
            .map(|parameter| HoleParameter {
                name: parameter.name.clone(),
                r#type: format_type(&parameter.ty),
            })
            .collect(),
        return_type: format_type(&function.return_type),
        allowed_effects: function.effects.clone(),
        contracts: Contracts {
            requires: function.requires.iter().map(format_expr).collect(),
            ensures: function.ensures.iter().map(format_expr).collect(),
        },
        type_invariants,
        ghost_helpers,
        type_definitions,
        effect_signatures,
        available_helpers,
        local_bindings,
        doc_comment,
    }
}

fn collect_type_names_from_raw(raw: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let mut chars = raw.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_ascii_alphanumeric() || next_ch == '_' {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let ident = &raw[start..end];
            if seen.insert(ident.to_string()) {
                out.push(ident.to_string());
            }
        }
    }
}

fn is_builtin_type_name(name: &str) -> bool {
    matches!(
        name,
        "Option" | "Result" | "List" | "Int" | "Float" | "Decimal" | "Bool" | "String" | "Unit"
    )
}

fn collect_custom_type_names(ty: &Type, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let Type::Custom(raw) = ty else {
        return;
    };
    let mut all = Vec::new();
    collect_type_names_from_raw(raw, &mut HashSet::new(), &mut all);
    for name in all {
        if !is_builtin_type_name(&name) && seen.insert(name.clone()) {
            out.push(name);
        }
    }
}

fn collect_referenced_type_names(ty: &Type, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let Type::Custom(raw) = ty else {
        return;
    };
    collect_type_names_from_raw(raw, seen, out);
}

fn collect_expr_type_candidates(expr: &Expr, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    axiom_ast::visit_expr(expr, &mut |e| match e {
        Expr::RecordInit {
            ty_name: Some(name),
            ..
        } => {
            if seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        Expr::Ident(name) => {
            if seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        Expr::FieldAccess { target, .. } => {
            if let Expr::Ident(name) = target.as_ref() {
                if seen.insert(name.clone()) {
                    out.push(name.clone());
                }
            }
        }
        _ => {}
    });
}

fn type_def_name(def: &TypeDef) -> &str {
    match def {
        TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name,
    }
}

fn format_type_def(def: &TypeDef) -> TypeDefinitionContext {
    match def {
        TypeDef::Record { name, fields, .. } => {
            let definition = if fields.is_empty() {
                format!("type {name} = {{}}")
            } else {
                let fields_str = fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("type {name} = {{ {fields_str} }}")
            };
            TypeDefinitionContext {
                name: name.clone(),
                kind: "record".into(),
                definition,
            }
        }
        TypeDef::Enum { name, variants } => {
            let variants_str = variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        v.name.clone()
                    } else {
                        let fields_str = v
                            .fields
                            .iter()
                            .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{}({fields_str})", v.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(" | ");
            let definition = if variants_str.is_empty() {
                format!("type {name} =")
            } else {
                format!("type {name} = | {variants_str}")
            };
            TypeDefinitionContext {
                name: name.clone(),
                kind: "enum".into(),
                definition,
            }
        }
    }
}

fn expand_type_definitions_queue(
    module: &Module,
    initial: Vec<String>,
    seen_candidates: &mut HashSet<String>,
    emitted: &mut HashSet<String>,
    defs: &mut Vec<TypeDefinitionContext>,
) {
    let mut queue: VecDeque<String> = initial.into_iter().collect();

    while let Some(type_name) = queue.pop_front() {
        if let Some(def) = module.types.iter().find(|d| type_def_name(d) == type_name) {
            if !emitted.insert(type_name) {
                continue;
            }
            defs.push(format_type_def(def));

            let mut nested = Vec::new();
            match def {
                TypeDef::Record {
                    fields, invariants, ..
                } => {
                    for field in fields {
                        collect_referenced_type_names(&field.ty, seen_candidates, &mut nested);
                    }
                    for inv in invariants {
                        collect_expr_type_candidates(inv, seen_candidates, &mut nested);
                    }
                }
                TypeDef::Enum { variants, .. } => {
                    for variant in variants {
                        for field in &variant.fields {
                            collect_referenced_type_names(&field.ty, seen_candidates, &mut nested);
                        }
                    }
                }
            }
            for name in nested {
                queue.push_back(name);
            }
        }
    }
}

fn collect_type_definitions(
    module: &Module,
    function: &FunctionDecl,
    invariant_exprs: &[&Expr],
    local_bindings: &[HoleParameter],
) -> (Vec<TypeDefinitionContext>, HashSet<String>, HashSet<String>) {
    let mut seen_candidates = HashSet::new();
    let mut initial = Vec::new();

    for param in &function.params {
        collect_referenced_type_names(&param.ty, &mut seen_candidates, &mut initial);
    }
    collect_referenced_type_names(&function.return_type, &mut seen_candidates, &mut initial);
    for req in &function.requires {
        collect_expr_type_candidates(req, &mut seen_candidates, &mut initial);
    }
    for ens in &function.ensures {
        collect_expr_type_candidates(ens, &mut seen_candidates, &mut initial);
    }
    for inv in invariant_exprs {
        collect_expr_type_candidates(inv, &mut seen_candidates, &mut initial);
    }
    for binding in local_bindings {
        collect_type_names_from_raw(&binding.r#type, &mut seen_candidates, &mut initial);
    }

    let mut emitted = HashSet::new();
    let mut defs = Vec::new();
    expand_type_definitions_queue(
        module,
        initial,
        &mut seen_candidates,
        &mut emitted,
        &mut defs,
    );

    (defs, emitted, seen_candidates)
}

fn expand_type_definitions_from_helpers(
    module: &Module,
    helpers: &[&FunctionDecl],
    seen_candidates: &mut HashSet<String>,
    emitted: &mut HashSet<String>,
    defs: &mut Vec<TypeDefinitionContext>,
) {
    let mut initial = Vec::new();
    for helper in helpers {
        for param in &helper.params {
            collect_referenced_type_names(&param.ty, seen_candidates, &mut initial);
        }
        collect_referenced_type_names(&helper.return_type, seen_candidates, &mut initial);
    }
    expand_type_definitions_queue(module, initial, seen_candidates, emitted, defs);
}

fn collect_effect_signatures(
    module: &Module,
    function: &FunctionDecl,
) -> Vec<EffectSignatureContext> {
    let mut seen = HashSet::new();
    let mut contexts = Vec::new();
    for effect_name in &function.effects {
        if !seen.insert(effect_name.clone()) {
            continue;
        }
        if let Some(effect) = module.effects.iter().find(|e| &e.name == effect_name) {
            let operations = effect
                .operations
                .iter()
                .map(|op| {
                    let params = op
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "fn {}({}): {}",
                        op.name,
                        params,
                        format_type(&op.return_type)
                    )
                })
                .collect();
            contexts.push(EffectSignatureContext {
                effect_name: effect.name.clone(),
                operations,
            });
        }
    }
    contexts
}

fn format_function_signature(function: &FunctionDecl) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, format_type(&parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let prefix = if function.is_ghost { "ghost fn" } else { "fn" };
    format!(
        "{prefix} {}({}) -> {}",
        function.name,
        params,
        format_type(&function.return_type)
    )
}

fn is_pure_helper(candidate: &FunctionDecl, target_fn_name: &str) -> bool {
    !candidate.is_ghost && candidate.effects.is_empty() && candidate.name != target_fn_name
}

fn helper_signature_types_compatible(
    helper: &FunctionDecl,
    reachable_custom_types: &HashSet<String>,
) -> bool {
    let mut custom_types = Vec::new();
    let mut seen = HashSet::new();
    for param in &helper.params {
        collect_custom_type_names(&param.ty, &mut seen, &mut custom_types);
    }
    collect_custom_type_names(&helper.return_type, &mut seen, &mut custom_types);
    custom_types
        .iter()
        .all(|name| reachable_custom_types.contains(name))
}

fn enqueue_pure_helpers<'a>(
    pure_by_name: &HashMap<&'a str, &'a FunctionDecl>,
    expr: &Expr,
    visited: &mut HashSet<&'a str>,
    queue: &mut VecDeque<&'a FunctionDecl>,
) {
    let mut called_names = Vec::new();
    collect_called_ident_names(expr, &mut called_names);
    for callee_name in called_names {
        if let Some(&helper) = pure_by_name.get(callee_name.as_str()) {
            if visited.insert(helper.name.as_str()) {
                queue.push_back(helper);
            }
        }
    }
}

fn collect_available_helpers<'a>(
    module: &'a Module,
    function: &FunctionDecl,
    invariant_exprs: &[&Expr],
    ghost_decls: &[&FunctionDecl],
    reachable_custom_types: &HashSet<String>,
) -> (Vec<HelperFunctionContext>, Vec<&'a FunctionDecl>) {
    let pure_candidates: Vec<&'a FunctionDecl> = module
        .functions
        .iter()
        .filter(|f| is_pure_helper(f, &function.name))
        .collect();
    let pure_by_name: HashMap<&'a str, &'a FunctionDecl> = pure_candidates
        .iter()
        .map(|&f| (f.name.as_str(), f))
        .collect();

    let mut referenced_helpers: HashSet<&'a str> = HashSet::new();
    let mut queue: VecDeque<&'a FunctionDecl> = VecDeque::new();

    for req in &function.requires {
        enqueue_pure_helpers(&pure_by_name, req, &mut referenced_helpers, &mut queue);
    }
    for ens in &function.ensures {
        enqueue_pure_helpers(&pure_by_name, ens, &mut referenced_helpers, &mut queue);
    }
    enqueue_pure_helpers(
        &pure_by_name,
        &function.body,
        &mut referenced_helpers,
        &mut queue,
    );
    for inv in invariant_exprs {
        enqueue_pure_helpers(&pure_by_name, inv, &mut referenced_helpers, &mut queue);
    }
    for ghost_fn in ghost_decls {
        for req in &ghost_fn.requires {
            enqueue_pure_helpers(&pure_by_name, req, &mut referenced_helpers, &mut queue);
        }
        for ens in &ghost_fn.ensures {
            enqueue_pure_helpers(&pure_by_name, ens, &mut referenced_helpers, &mut queue);
        }
        enqueue_pure_helpers(
            &pure_by_name,
            &ghost_fn.body,
            &mut referenced_helpers,
            &mut queue,
        );
    }

    while let Some(helper) = queue.pop_front() {
        for req in &helper.requires {
            enqueue_pure_helpers(&pure_by_name, req, &mut referenced_helpers, &mut queue);
        }
        for ens in &helper.ensures {
            enqueue_pure_helpers(&pure_by_name, ens, &mut referenced_helpers, &mut queue);
        }
        enqueue_pure_helpers(
            &pure_by_name,
            &helper.body,
            &mut referenced_helpers,
            &mut queue,
        );
    }

    let allow_unreferenced =
        pure_candidates.len() <= 4 || (function.requires.is_empty() && function.ensures.is_empty());

    let mut contexts = Vec::new();
    let mut retained_decls = Vec::new();
    for helper in pure_candidates {
        let is_referenced = referenced_helpers.contains(helper.name.as_str());
        let include = is_referenced
            || (allow_unreferenced
                && !helper.name.contains("__")
                && helper_signature_types_compatible(helper, reachable_custom_types));
        if include {
            contexts.push(HelperFunctionContext {
                name: helper.name.clone(),
                signature: format_function_signature(helper),
                requires: helper.requires.iter().map(format_expr).collect(),
                ensures: helper.ensures.iter().map(format_expr).collect(),
            });
            retained_decls.push(helper);
        }
    }

    (contexts, retained_decls)
}

fn collect_type_invariants<'a>(
    module: &'a Module,
    function: &FunctionDecl,
) -> (Vec<TypeInvariantContext>, Vec<&'a Expr>) {
    let mut seen = HashSet::new();
    let mut referenced_names = Vec::new();
    for param in &function.params {
        collect_referenced_type_names(&param.ty, &mut seen, &mut referenced_names);
    }
    collect_referenced_type_names(&function.return_type, &mut seen, &mut referenced_names);

    let mut contexts = Vec::new();
    let mut invariant_exprs = Vec::new();
    for type_name in referenced_names {
        if let Some((name, invariants)) = module.types.iter().find_map(|def| match def {
            TypeDef::Record {
                name, invariants, ..
            } if name == &type_name && !invariants.is_empty() => Some((name, invariants)),
            _ => None,
        }) {
            contexts.push(TypeInvariantContext {
                type_name: name.clone(),
                invariants: invariants.iter().map(format_expr).collect(),
            });
            invariant_exprs.extend(invariants.iter());
        }
    }
    (contexts, invariant_exprs)
}

fn collect_called_ident_names(expr: &Expr, out: &mut Vec<String>) {
    axiom_ast::visit_expr(expr, &mut |e| {
        if let Expr::Call { callee, .. } = e {
            if let Expr::Ident(name) = callee.as_ref() {
                out.push(name.clone());
            }
        }
    });
}

fn format_ghost_signature(function: &FunctionDecl) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, format_type(&parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "ghost fn {}({}) -> {}",
        function.name,
        params,
        format_type(&function.return_type)
    )
}

fn enqueue_ghost_helpers<'a>(
    module: &'a Module,
    expr: &Expr,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<&'a FunctionDecl>,
    helpers: &mut Vec<GhostHelperContext>,
) {
    let mut called_names = Vec::new();
    collect_called_ident_names(expr, &mut called_names);
    for callee_name in called_names {
        if let Some(ghost_fn) = module
            .functions
            .iter()
            .find(|f| f.is_ghost && f.name == callee_name)
        {
            if visited.insert(ghost_fn.name.clone()) {
                helpers.push(GhostHelperContext {
                    name: ghost_fn.name.clone(),
                    signature: format_ghost_signature(ghost_fn),
                    body: format_expr(&ghost_fn.body),
                });
                queue.push_back(ghost_fn);
            }
        }
    }
}

fn collect_ghost_helpers<'a>(
    module: &'a Module,
    function: &FunctionDecl,
    invariant_exprs: &[&Expr],
) -> (Vec<GhostHelperContext>, Vec<&'a FunctionDecl>) {
    let mut visited = HashSet::new();
    let mut queue: VecDeque<&'a FunctionDecl> = VecDeque::new();
    let mut helpers = Vec::new();
    let mut decls = Vec::new();

    for req in &function.requires {
        enqueue_ghost_helpers(module, req, &mut visited, &mut queue, &mut helpers);
    }
    for ens in &function.ensures {
        enqueue_ghost_helpers(module, ens, &mut visited, &mut queue, &mut helpers);
    }
    for inv in invariant_exprs {
        enqueue_ghost_helpers(module, inv, &mut visited, &mut queue, &mut helpers);
    }

    while let Some(ghost_fn) = queue.pop_front() {
        decls.push(ghost_fn);
        for req in &ghost_fn.requires {
            enqueue_ghost_helpers(module, req, &mut visited, &mut queue, &mut helpers);
        }
        for ens in &ghost_fn.ensures {
            enqueue_ghost_helpers(module, ens, &mut visited, &mut queue, &mut helpers);
        }
        enqueue_ghost_helpers(
            module,
            &ghost_fn.body,
            &mut visited,
            &mut queue,
            &mut helpers,
        );
    }

    (helpers, decls)
}

fn flatten_local_bindings(scopes: &[Vec<HoleParameter>]) -> Vec<HoleParameter> {
    let mut out: Vec<HoleParameter> = Vec::new();
    for scope in scopes {
        for binding in scope {
            if let Some(existing) = out.iter_mut().find(|b| b.name == binding.name) {
                existing.r#type = binding.r#type.clone();
            } else {
                out.push(binding.clone());
            }
        }
    }
    out
}

fn resolve_variant_def<'a>(
    module: &'a Module,
    enum_name: Option<&str>,
    expected_ty: Option<&Type>,
    variant_name: &str,
) -> Option<&'a VariantDef> {
    let target_enum = enum_name.or(match expected_ty {
        Some(Type::Custom(name)) => Some(name.as_str()),
        _ => None,
    });

    if let Some(ename) = target_enum {
        for ty_def in &module.types {
            if let TypeDef::Enum { name, variants } = ty_def {
                if name == ename {
                    return variants.iter().find(|v| v.name == variant_name);
                }
            }
        }
        return None;
    }

    let mut matches = Vec::new();
    for ty_def in &module.types {
        if let TypeDef::Enum { variants, .. } = ty_def {
            for v in variants {
                if v.name == variant_name {
                    matches.push(v);
                }
            }
        }
    }
    if matches.len() == 1 {
        matches.pop()
    } else {
        None
    }
}

fn bind_pattern_with_tracking(
    module: &Module,
    pattern: &Pattern,
    expected_ty: Option<&Type>,
    env: &mut TypeEnv<'_>,
    scope: &mut Vec<HoleParameter>,
) {
    match pattern {
        Pattern::Ident(id) => {
            let ty_str = expected_ty
                .map(format_type)
                .unwrap_or_else(|| "Unknown".into());
            if let Some(ty) = expected_ty {
                env.insert(id.clone(), ty.clone());
            }
            scope.push(HoleParameter {
                name: id.clone(),
                r#type: ty_str,
            });
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            if let Some(variant) =
                resolve_variant_def(module, enum_name.as_deref(), expected_ty, variant_name)
            {
                for (pat, field_def) in fields.iter().zip(variant.fields.iter()) {
                    bind_pattern_with_tracking(module, pat, Some(&field_def.ty), env, scope);
                }
            } else {
                for pat in fields {
                    bind_pattern_with_tracking(module, pat, None, env, scope);
                }
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn collect_hole_occurrences<'a>(
    module: &Module,
    expression: &'a Expr,
    env: &mut TypeEnv<'_>,
    scopes: &mut Vec<Vec<HoleParameter>>,
    out: &mut Vec<HoleOccurrence<'a>>,
) {
    match expression {
        Expr::Hole(hole_id) => out.push(HoleOccurrence {
            hole_id,
            local_bindings: flatten_local_bindings(scopes),
        }),
        Expr::BinaryOp { left, right, .. } => {
            collect_hole_occurrences(module, left, env, scopes, out);
            collect_hole_occurrences(module, right, env, scopes, out);
        }
        Expr::UnaryOp { operand, .. } | Expr::Let { value: operand, .. } => {
            collect_hole_occurrences(module, operand, env, scopes, out);
        }
        Expr::Block { statements, tail } => {
            env.push_scope();
            scopes.push(Vec::new());
            for statement in statements {
                collect_hole_occurrences(module, statement, env, scopes, out);
                if let Expr::Let { name, value } = statement {
                    let ty_opt = env.infer_type(value);
                    let ty_str = ty_opt
                        .as_ref()
                        .map(format_type)
                        .unwrap_or_else(|| "Unknown".into());
                    if let Some(ty) = ty_opt {
                        env.insert(name.clone(), ty);
                    }
                    if let Some(scope) = scopes.last_mut() {
                        scope.push(HoleParameter {
                            name: name.clone(),
                            r#type: ty_str,
                        });
                    }
                }
            }
            if let Some(tail) = tail {
                collect_hole_occurrences(module, tail, env, scopes, out);
            }
            scopes.pop();
            env.pop_scope();
        }
        Expr::Call { callee, args } => {
            collect_hole_occurrences(module, callee, env, scopes, out);
            for argument in args {
                collect_hole_occurrences(module, argument, env, scopes, out);
            }
        }
        Expr::FieldAccess { target, .. } => {
            collect_hole_occurrences(module, target, env, scopes, out);
        }
        Expr::RecordInit { fields, .. } => {
            for (_, value) in fields {
                collect_hole_occurrences(module, value, env, scopes, out);
            }
        }
        Expr::RecordUpdate { base, updates, .. } => {
            collect_hole_occurrences(module, base, env, scopes, out);
            for (_, value) in updates {
                collect_hole_occurrences(module, value, env, scopes, out);
            }
        }
        Expr::Match { target, arms } => {
            collect_hole_occurrences(module, target, env, scopes, out);
            let target_ty = env.infer_type(target);
            for arm in arms {
                env.push_scope();
                let mut arm_scope = Vec::new();
                bind_pattern_with_tracking(
                    module,
                    &arm.pattern,
                    target_ty.as_ref(),
                    env,
                    &mut arm_scope,
                );
                scopes.push(arm_scope);
                collect_hole_occurrences(module, &arm.body, env, scopes, out);
                scopes.pop();
                env.pop_scope();
            }
        }
        Expr::ListLit(elems) => {
            for elem in elems {
                collect_hole_occurrences(module, elem, env, scopes, out);
            }
        }
        Expr::Index { target, index } => {
            collect_hole_occurrences(module, target, env, scopes, out);
            collect_hole_occurrences(module, index, env, scopes, out);
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        }
        | Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            collect_hole_occurrences(module, start, env, scopes, out);
            collect_hole_occurrences(module, end, env, scopes, out);
            env.push_scope();
            env.insert(var.clone(), Type::Int);
            scopes.push(vec![HoleParameter {
                name: var.clone(),
                r#type: "Int".into(),
            }]);
            collect_hole_occurrences(module, body, env, scopes, out);
            scopes.pop();
            env.pop_scope();
        }
        Expr::Literal(_) | Expr::Ident(_) | Expr::Raw(_) => {}
    }
}

fn format_type(ty: &Type) -> String {
    match ty {
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "Bool".into(),
        Type::String => "String".into(),
        Type::Unit => "()".into(),
        Type::Custom(name) => name.clone(),
    }
}

fn format_expr(expression: &Expr) -> String {
    format_expr_at_precedence(expression, 0)
}

fn format_expr_at_precedence(expression: &Expr, parent_precedence: u8) -> String {
    let (text, precedence) = match expression {
        Expr::Literal(literal) => (format_literal(literal), 8),
        Expr::Ident(name) => (name.clone(), 8),
        Expr::Hole(hole_id) => (format!("?{hole_id}"), 8),
        Expr::BinaryOp { left, op, right } => {
            let (operator, precedence, right_precedence) = match op {
                BinaryOperator::Implies => ("=>", 1, 1),
                BinaryOperator::Or => ("||", 1, 2),
                BinaryOperator::And => ("&&", 2, 3),
                BinaryOperator::GreaterThan => (">", 3, 4),
                BinaryOperator::GreaterThanOrEqual => (">=", 3, 4),
                BinaryOperator::LessThan => ("<", 3, 4),
                BinaryOperator::LessThanOrEqual => ("<=", 3, 4),
                BinaryOperator::Equal => ("==", 3, 4),
                BinaryOperator::NotEqual => ("!=", 3, 4),
                BinaryOperator::Is => ("is", 3, 4),
                BinaryOperator::Add => ("+", 4, 5),
                BinaryOperator::Subtract => ("-", 4, 5),
                BinaryOperator::Multiply => ("*", 5, 6),
                BinaryOperator::Divide => ("/", 5, 6),
                BinaryOperator::Modulo => ("%", 5, 6),
            };
            (
                format!(
                    "{} {operator} {}",
                    format_expr_at_precedence(left, precedence),
                    format_expr_at_precedence(right, right_precedence)
                ),
                precedence,
            )
        }
        Expr::UnaryOp { op, operand } => {
            let operator = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            (
                format!("{operator}{}", format_expr_at_precedence(operand, 6)),
                6,
            )
        }
        Expr::Let { name, value } => (format!("let {name} = {}", format_expr(value)), 0),
        Expr::Block { statements, tail } => {
            let mut parts = statements.iter().map(format_expr).collect::<Vec<_>>();
            if let Some(tail) = tail {
                parts.push(format_expr(tail));
            }
            (format!("{{ {} }}", parts.join("; ")), 8)
        }
        Expr::Call { callee, args } => (
            format!(
                "{}({})",
                format_expr_at_precedence(callee, 7),
                args.iter().map(format_expr).collect::<Vec<_>>().join(", ")
            ),
            7,
        ),
        Expr::FieldAccess { target, field } => (
            format!("{}.{field}", format_expr_at_precedence(target, 7)),
            7,
        ),
        Expr::RecordInit { ty_name, fields } => {
            let name = ty_name.as_deref().unwrap_or("");
            let fields = fields
                .iter()
                .map(|(field, value)| format!("{field}: {}", format_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            (format!("{name} {{ {fields} }}"), 8)
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let prefix = ty_name
                .as_deref()
                .map(|n| format!("{n} "))
                .unwrap_or_default();
            let updates = updates
                .iter()
                .map(|(field, value)| format!("{field}: {}", format_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            let separator = if updates.is_empty() { "" } else { ", " };
            (
                format!("{prefix}{{ ...{}{separator}{updates} }}", format_expr(base)),
                8,
            )
        }
        Expr::Match { target, arms } => {
            let arms = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{} => {}",
                        format_pattern(&arm.pattern),
                        format_expr(&arm.body)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            (format!("match {} {{ {arms} }}", format_expr(target)), 8)
        }
        Expr::ListLit(elems) => (
            format!(
                "[{}]",
                elems.iter().map(format_expr).collect::<Vec<_>>().join(", ")
            ),
            8,
        ),
        Expr::Index { target, index } => (
            format!(
                "{}[{}]",
                format_expr_at_precedence(target, 7),
                format_expr(index)
            ),
            7,
        ),
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => (
            format!(
                "forall {var} in {}..{} {{ {} }}",
                format_expr(start),
                format_expr(end),
                format_expr(body)
            ),
            8,
        ),
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => (
            format!(
                "exists {var} in {}..{} {{ {} }}",
                format_expr(start),
                format_expr(end),
                format_expr(body)
            ),
            8,
        ),
        Expr::Raw(source) => (source.clone(), 8),
    };

    if precedence < parent_precedence {
        format!("({text})")
    } else {
        text
    }
}

fn format_literal(literal: &Literal) -> String {
    match literal {
        Literal::Int(value) => value.to_string(),
        Literal::Float(value) if value.fract() == 0.0 => format!("{value:.1}"),
        Literal::Float(value) => value.to_string(),
        Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
        Literal::Bool(value) => value.to_string(),
        Literal::String(value) => {
            serde_json::to_string(value).expect("string literal serialization cannot fail")
        }
        Literal::Unit => "()".into(),
    }
}

fn format_pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Wildcard => "_".into(),
        Pattern::Literal(literal) => format_literal(literal),
        Pattern::Ident(name) => name.clone(),
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let prefix = enum_name
                .as_ref()
                .map(|name| format!("{name}."))
                .unwrap_or_default();
            if fields.is_empty() {
                format!("{prefix}{variant_name}")
            } else {
                format!(
                    "{prefix}{variant_name}({})",
                    fields
                        .iter()
                        .map(format_pattern)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    }
}
