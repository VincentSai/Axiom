//! Pure parsing entry points for Axiom source code.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use axiom_ast::{
    BinaryOperator, EffectDecl, EffectOp, Expr, FieldDef, FunctionDecl, FunctionParam, Literal,
    MatchArm, Module, Pattern, Type, TypeDef, UnaryOperator, VariantDef,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDecl {
    pub path: String,
    pub alias: Option<String>,
}

impl ImportDecl {
    pub fn format_source(&self) -> String {
        match &self.alias {
            Some(alias) => format!("import \"{}\" as {alias};", self.path),
            None => format!("import \"{}\";", self.path),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedFile {
    pub imports: Vec<ImportDecl>,
    pub module: Module,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    Io { path: PathBuf, message: String },
    Parse { path: PathBuf, error: ParseError },
    CircularImport { chain: Vec<PathBuf> },
    PathTraversal { path: PathBuf, root: PathBuf },
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(formatter, "failed to load `{}`: {message}", path.display())
            }
            Self::Parse { path, error } => {
                write!(formatter, "failed to parse `{}`: {error}", path.display())
            }
            Self::CircularImport { chain } => {
                let rendered = chain
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(" -> ");
                write!(formatter, "circular import detected: {rendered}")
            }
            Self::PathTraversal { path, root } => {
                write!(
                    formatter,
                    "import path `{}` escapes root directory `{}`",
                    path.display(),
                    root.display()
                )
            }
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse { error, .. } => Some(error),
            Self::Io { .. } | Self::CircularImport { .. } | Self::PathTraversal { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} at line {}, column {}",
            self.message, self.line, self.column
        )
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeparatorSite {
    MatchArm,
    RecordField,
    CallArgument,
}

impl SeparatorSite {
    pub fn name(self) -> &'static str {
        match self {
            Self::MatchArm => "match_arm",
            Self::RecordField => "record_field",
            Self::CallArgument => "call_argument",
        }
    }

    fn message(self) -> String {
        format!("expected `,` between {} entries", self.name())
    }
}

impl ParseError {
    /// Keep the public three-field error compatible. Both the parser and the
    /// decoder use the same closed set of sites and one message constructor.
    pub fn separator_site(&self) -> Option<SeparatorSite> {
        [
            SeparatorSite::MatchArm,
            SeparatorSite::RecordField,
            SeparatorSite::CallArgument,
        ]
        .into_iter()
        .find(|site| self.message == site.message())
    }
}

pub fn parse_file_with_imports(source: &str) -> Result<ParsedFile, ParseError> {
    let mut parser = Parser::new(source);
    parser.skip_whitespace();
    parser.check_unterminated_comment()?;
    let mut imports = Vec::new();
    let mut seen_aliases = HashSet::new();
    let mut types = Vec::new();
    let mut functions = Vec::new();
    let mut effects = Vec::new();
    while !parser.is_at_end() {
        let step_res = if parser.starts_word("import") {
            parser.parse_import().and_then(|v| {
                if let Some(ref alias) = v.alias {
                    if !seen_aliases.insert(alias.clone()) {
                        return Err(parser.error(format!("duplicate import alias `{alias}`")));
                    }
                }
                imports.push(v);
                Ok(())
            })
        } else if parser.starts_word("type") {
            parser.parse_type_definition().map(|v| types.push(v))
        } else if parser.starts_word("effect") {
            parser.parse_effect().map(|v| effects.push(v))
        } else if parser.starts_word("ghost") {
            parser.parse_ghost_function().map(|v| functions.push(v))
        } else if parser.starts_word("fn") {
            parser.parse_function(false).map(|v| functions.push(v))
        } else {
            Err(parser
                .error("expected `import`, `type`, `effect`, `fn`, or `ghost fn` declaration"))
        };
        if let Err(err) = step_res {
            parser.check_unterminated_comment()?;
            return Err(err);
        }
        parser.skip_whitespace();
        parser.check_unterminated_comment()?;
    }
    parser.check_unterminated_comment()?;
    Ok(ParsedFile {
        imports,
        module: Module {
            types,
            functions,
            effects,
        },
    })
}

pub fn parse_module(source: &str) -> Result<Module, ParseError> {
    parse_file_with_imports(source).map(|parsed| parsed.module)
}

pub fn load_module_with_imports(entry_path: &Path) -> Result<(Module, Vec<PathBuf>), LoadError> {
    let canonical_entry = fs::canonicalize(entry_path).map_err(|error| LoadError::Io {
        path: entry_path.to_path_buf(),
        message: error.to_string(),
    })?;
    let root_dir = canonical_entry
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    load_module_graph(&canonical_entry, &root_dir, None)
}

pub fn load_module_with_imports_from_source(
    entry_path: &Path,
    entry_source: &str,
) -> Result<(Module, Vec<PathBuf>), LoadError> {
    let canonical_entry = if entry_path.exists() {
        fs::canonicalize(entry_path).map_err(|error| LoadError::Io {
            path: entry_path.to_path_buf(),
            message: error.to_string(),
        })?
    } else {
        let raw_parent = entry_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canon_parent = fs::canonicalize(raw_parent).map_err(|error| LoadError::Io {
            path: raw_parent.to_path_buf(),
            message: error.to_string(),
        })?;
        match entry_path.file_name() {
            Some(name) => canon_parent.join(name),
            None => canon_parent,
        }
    };
    let root_dir = canonical_entry
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    load_module_graph(&canonical_entry, &root_dir, Some(entry_source))
}

struct LoadedNode {
    parsed: ParsedFile,
    edges: Vec<(Option<String>, PathBuf)>,
    is_unqualified: bool,
}

#[derive(Default)]
struct OwnSymbols {
    records: HashSet<String>,
    enums: HashMap<String, Vec<String>>,
    effects: HashSet<String>,
    functions: HashSet<String>,
}

impl OwnSymbols {
    fn from_module(module: &Module) -> Self {
        let mut own = Self::default();
        for ty in &module.types {
            match ty {
                TypeDef::Record { name, .. } => {
                    own.records.insert(name.clone());
                }
                TypeDef::Enum { name, variants } => {
                    own.enums.insert(
                        name.clone(),
                        variants.iter().map(|v| v.name.clone()).collect(),
                    );
                }
            }
        }
        for eff in &module.effects {
            own.effects.insert(eff.name.clone());
        }
        for func in &module.functions {
            own.functions.insert(func.name.clone());
        }
        own
    }

    fn has_type(&self, name: &str) -> bool {
        self.records.contains(name) || self.enums.contains_key(name)
    }

    fn all_declared_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        names.extend(self.records.iter().cloned());
        names.extend(self.enums.keys().cloned());
        names.extend(self.effects.iter().cloned());
        names.extend(self.functions.iter().cloned());
        names
    }

    fn unique_variant(&self, variant: &str) -> Option<&str> {
        let mut found: Option<&str> = None;
        for (enum_name, variants) in &self.enums {
            if variants.iter().any(|v| v == variant) {
                if found.is_some() {
                    return None;
                }
                found = Some(enum_name.as_str());
            }
        }
        found
    }
}

#[derive(Default, Clone)]
struct ExportedSymbols {
    records: HashMap<String, String>,
    enums: HashMap<String, String>,
    variants_to_enum: HashMap<String, Option<String>>,
    effects: HashMap<String, String>,
    functions: HashMap<String, String>,
}

impl ExportedSymbols {
    fn lookup_type(&self, bare: &str) -> Option<&str> {
        self.records
            .get(bare)
            .or_else(|| self.enums.get(bare))
            .map(String::as_str)
    }

    fn record_variant(&mut self, variant: String, canonical_enum: String) {
        match self.variants_to_enum.get(&variant) {
            None => {
                self.variants_to_enum.insert(variant, Some(canonical_enum));
            }
            Some(Some(existing)) if existing == &canonical_enum => {}
            Some(_) => {
                self.variants_to_enum.insert(variant, None);
            }
        }
    }

    fn merge_from(&mut self, other: &ExportedSymbols) {
        for (k, v) in &other.records {
            self.records.insert(k.clone(), v.clone());
        }
        for (k, v) in &other.enums {
            self.enums.insert(k.clone(), v.clone());
        }
        for (variant, target) in &other.variants_to_enum {
            match target {
                Some(canon_enum) => self.record_variant(variant.clone(), canon_enum.clone()),
                None => {
                    self.variants_to_enum.insert(variant.clone(), None);
                }
            }
        }
        for (k, v) in &other.effects {
            self.effects.insert(k.clone(), v.clone());
        }
        for (k, v) in &other.functions {
            self.functions.insert(k.clone(), v.clone());
        }
    }

    fn unique_variant_enum(&self, variant: &str) -> Option<String> {
        self.variants_to_enum.get(variant).and_then(Clone::clone)
    }
}

fn load_module_graph(
    canonical_entry: &Path,
    root_dir: &Path,
    entry_source_override: Option<&str>,
) -> Result<(Module, Vec<PathBuf>), LoadError> {
    // Pass 1: Discover and parse all reachable files in topological post-order.
    let mut nodes: HashMap<PathBuf, LoadedNode> = HashMap::new();
    let mut in_progress: Vec<PathBuf> = Vec::new();
    let mut loaded_paths: Vec<PathBuf> = Vec::new();

    discover_module_recursive(
        canonical_entry,
        root_dir,
        true,
        entry_source_override,
        &mut nodes,
        &mut in_progress,
        &mut loaded_paths,
    )?;

    // Pass 2: Assign deterministic canonical prefixes and lower ASTs.
    let own_symbols: HashMap<PathBuf, OwnSymbols> = nodes
        .iter()
        .map(|(path, node)| (path.clone(), OwnSymbols::from_module(&node.parsed.module)))
        .collect();

    let mut all_unqualified_names: HashSet<String> = HashSet::new();
    for (path, node) in &nodes {
        if node.is_unqualified {
            for name in own_symbols[path].all_declared_names() {
                all_unqualified_names.insert(name);
            }
        }
    }

    let mut prefixes: HashMap<PathBuf, String> = HashMap::new();
    let mut aliased_only: Vec<(String, PathBuf)> = Vec::new();
    for (path, node) in &nodes {
        if node.is_unqualified {
            prefixes.insert(path.clone(), String::new());
        } else {
            aliased_only.push((normalized_relative_path(path, root_dir), path.clone()));
        }
    }
    aliased_only.sort_by(|a, b| a.0.cmp(&b.0));

    let mut used_prefixes: HashSet<String> = HashSet::new();
    let mut used_canonical_names: HashSet<String> = all_unqualified_names.clone();
    for (rel_str, path) in aliased_only {
        let own_names = own_symbols[&path].all_declared_names();
        let stem = sanitize_prefix_stem(&rel_str);
        let mut candidate = format!("{stem}__");
        let mut suffix = 2usize;
        while used_prefixes.contains(&candidate)
            || all_unqualified_names.contains(&candidate)
            || own_names
                .iter()
                .any(|n| used_canonical_names.contains(&format!("{candidate}{n}")))
        {
            candidate = format!("{stem}_{suffix}__");
            suffix += 1;
        }
        used_prefixes.insert(candidate.clone());
        for n in own_names {
            used_canonical_names.insert(format!("{candidate}{n}"));
        }
        prefixes.insert(path, candidate);
    }

    // Build exported symbol tables in topological post-order (dependencies before dependents).
    let mut exported: HashMap<PathBuf, ExportedSymbols> = HashMap::new();
    for path in &loaded_paths {
        let node = &nodes[path];
        let own = &own_symbols[path];
        let own_prefix = &prefixes[path];
        let mut exp = ExportedSymbols::default();
        for (alias, dep_path) in &node.edges {
            if alias.is_none() {
                if let Some(dep_exp) = exported.get(dep_path) {
                    exp.merge_from(dep_exp);
                }
            }
        }
        for rec in &own.records {
            exp.records
                .insert(rec.clone(), format!("{own_prefix}{rec}"));
        }
        for (enum_name, variants) in &own.enums {
            let canon_enum = format!("{own_prefix}{enum_name}");
            exp.enums.insert(enum_name.clone(), canon_enum.clone());
            for variant in variants {
                exp.record_variant(variant.clone(), canon_enum.clone());
            }
        }
        for eff in &own.effects {
            exp.effects
                .insert(eff.clone(), format!("{own_prefix}{eff}"));
        }
        for func in &own.functions {
            exp.functions
                .insert(func.clone(), format!("{own_prefix}{func}"));
        }
        exported.insert(path.clone(), exp);
    }

    let mut merged = Module {
        types: Vec::new(),
        functions: Vec::new(),
        effects: Vec::new(),
    };

    for path in &loaded_paths {
        let node = &nodes[path];
        let own = &own_symbols[path];
        let own_prefix = &prefixes[path];
        let mut aliases: HashMap<String, &ExportedSymbols> = HashMap::new();
        for (alias, dep_path) in &node.edges {
            if let Some(alias_name) = alias {
                if let Some(dep_exp) = exported.get(dep_path) {
                    aliases.insert(alias_name.clone(), dep_exp);
                }
            }
        }
        let rewritten = rewrite_module(&node.parsed.module, own_prefix, own, &aliases);
        merged.types.extend(rewritten.types);
        merged.effects.extend(rewritten.effects);
        merged.functions.extend(rewritten.functions);
    }

    Ok((merged, loaded_paths))
}

fn normalized_relative_path(path: &Path, root_dir: &Path) -> String {
    let rel = path.strip_prefix(root_dir).unwrap_or(path);
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn sanitize_prefix_stem(rel_str: &str) -> String {
    let without_ext = rel_str.strip_suffix(".ax").unwrap_or(rel_str);
    let mut out = String::with_capacity(without_ext.len() + 2);
    for ch in without_ext.chars() {
        if ch == '/' {
            out.push_str("__");
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphabetic() {
        out.insert_str(0, "m_");
    }
    out
}

fn is_disallowed_import_path(import_path: &str) -> bool {
    if import_path.starts_with('/') || import_path.starts_with('\\') {
        return true;
    }
    let bytes = import_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    let p = Path::new(import_path);
    if p.is_absolute() {
        return true;
    }
    p.components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
}

fn discover_module_recursive(
    canonical_path: &Path,
    root_dir: &Path,
    unqualified: bool,
    source_override: Option<&str>,
    nodes: &mut HashMap<PathBuf, LoadedNode>,
    in_progress: &mut Vec<PathBuf>,
    loaded_paths: &mut Vec<PathBuf>,
) -> Result<(), LoadError> {
    if let Some(cycle_start) = in_progress.iter().position(|path| path == canonical_path) {
        let mut chain = in_progress[cycle_start..].to_vec();
        chain.push(canonical_path.to_path_buf());
        return Err(LoadError::CircularImport { chain });
    }

    if let Some(existing) = nodes.get_mut(canonical_path) {
        if unqualified {
            existing.is_unqualified = true;
        }
        return Ok(());
    }

    let parsed = if let Some(src) = source_override {
        parse_file_with_imports(src).map_err(|error| LoadError::Parse {
            path: canonical_path.to_path_buf(),
            error,
        })?
    } else {
        let source = fs::read_to_string(canonical_path).map_err(|error| LoadError::Io {
            path: canonical_path.to_path_buf(),
            message: error.to_string(),
        })?;
        parse_file_with_imports(&source).map_err(|error| LoadError::Parse {
            path: canonical_path.to_path_buf(),
            error,
        })?
    };

    in_progress.push(canonical_path.to_path_buf());

    let base_dir = canonical_path.parent().unwrap_or_else(|| Path::new("."));
    let mut edges = Vec::with_capacity(parsed.imports.len());
    for imp in &parsed.imports {
        if is_disallowed_import_path(&imp.path) {
            return Err(LoadError::PathTraversal {
                path: PathBuf::from(&imp.path),
                root: root_dir.to_path_buf(),
            });
        }
        let candidate = base_dir.join(&imp.path);
        let canonical_import = fs::canonicalize(&candidate).map_err(|error| LoadError::Io {
            path: candidate,
            message: error.to_string(),
        })?;
        if !canonical_import.starts_with(root_dir) {
            return Err(LoadError::PathTraversal {
                path: canonical_import,
                root: root_dir.to_path_buf(),
            });
        }
        discover_module_recursive(
            &canonical_import,
            root_dir,
            imp.alias.is_none(),
            None,
            nodes,
            in_progress,
            loaded_paths,
        )?;
        edges.push((imp.alias.clone(), canonical_import));
    }

    in_progress.pop();
    nodes.insert(
        canonical_path.to_path_buf(),
        LoadedNode {
            parsed,
            edges,
            is_unqualified: unqualified,
        },
    );
    loaded_paths.push(canonical_path.to_path_buf());

    Ok(())
}

fn rewrite_module(
    module: &Module,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
) -> Module {
    let types = module
        .types
        .iter()
        .map(|ty_def| match ty_def {
            TypeDef::Record {
                name,
                fields,
                invariants,
            } => {
                let mut inv_shadowed = HashSet::new();
                inv_shadowed.insert("self".to_owned());
                for f in fields {
                    inv_shadowed.insert(f.name.clone());
                }
                TypeDef::Record {
                    name: format!("{own_prefix}{name}"),
                    fields: fields
                        .iter()
                        .map(|f| FieldDef {
                            name: f.name.clone(),
                            ty: rewrite_type(&f.ty, own_prefix, own, aliases),
                        })
                        .collect(),
                    invariants: invariants
                        .iter()
                        .map(|inv| rewrite_expr(inv, own_prefix, own, aliases, &inv_shadowed))
                        .collect(),
                }
            }
            TypeDef::Enum { name, variants } => TypeDef::Enum {
                name: format!("{own_prefix}{name}"),
                variants: variants
                    .iter()
                    .map(|v| VariantDef {
                        name: v.name.clone(),
                        fields: v
                            .fields
                            .iter()
                            .map(|f| FieldDef {
                                name: f.name.clone(),
                                ty: rewrite_type(&f.ty, own_prefix, own, aliases),
                            })
                            .collect(),
                    })
                    .collect(),
            },
        })
        .collect();

    let effects = module
        .effects
        .iter()
        .map(|eff| EffectDecl {
            name: format!("{own_prefix}{}", eff.name),
            operations: eff
                .operations
                .iter()
                .map(|op| EffectOp {
                    name: op.name.clone(),
                    params: op
                        .params
                        .iter()
                        .map(|p| FunctionParam {
                            name: p.name.clone(),
                            ty: rewrite_type(&p.ty, own_prefix, own, aliases),
                        })
                        .collect(),
                    return_type: rewrite_type(&op.return_type, own_prefix, own, aliases),
                })
                .collect(),
        })
        .collect();

    let functions = module
        .functions
        .iter()
        .map(|func| {
            let mut base_shadowed = HashSet::new();
            for p in &func.params {
                base_shadowed.insert(p.name.clone());
            }
            let mut ens_shadowed = base_shadowed.clone();
            ens_shadowed.insert("result".to_owned());

            FunctionDecl {
                name: format!("{own_prefix}{}", func.name),
                params: func
                    .params
                    .iter()
                    .map(|p| FunctionParam {
                        name: p.name.clone(),
                        ty: rewrite_type(&p.ty, own_prefix, own, aliases),
                    })
                    .collect(),
                return_type: rewrite_type(&func.return_type, own_prefix, own, aliases),
                effects: func
                    .effects
                    .iter()
                    .map(|eff| rewrite_effect_name(eff, own_prefix, own, aliases))
                    .collect(),
                requires: func
                    .requires
                    .iter()
                    .map(|r| rewrite_expr(r, own_prefix, own, aliases, &base_shadowed))
                    .collect(),
                ensures: func
                    .ensures
                    .iter()
                    .map(|e| rewrite_expr(e, own_prefix, own, aliases, &ens_shadowed))
                    .collect(),
                body: rewrite_expr(&func.body, own_prefix, own, aliases, &base_shadowed),
                is_ghost: func.is_ghost,
            }
        })
        .collect();

    Module {
        types,
        functions,
        effects,
    }
}

fn rewrite_effect_name(
    eff: &str,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
) -> String {
    if let Some((alias, member)) = eff.split_once('.') {
        if !member.contains('.') {
            if let Some(exp) = aliases.get(alias) {
                if let Some(canon) = exp.effects.get(member) {
                    return canon.clone();
                }
            }
        }
        return eff.to_owned();
    }
    if !own_prefix.is_empty() && own.effects.contains(eff) {
        format!("{own_prefix}{eff}")
    } else {
        eff.to_owned()
    }
}

fn rewrite_type(
    ty: &Type,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
) -> Type {
    match ty {
        Type::Custom(raw) => Type::Custom(rewrite_type_str(raw, own_prefix, own, aliases)),
        other => other.clone(),
    }
}

fn rewrite_type_str(
    raw: &str,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
) -> String {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.find('<'), trimmed.rfind('>')) {
        let base = trimmed[..lt].trim();
        let rewritten_base = rewrite_base_type_name(base, own_prefix, own, aliases);
        let inner = &trimmed[lt + 1..gt];
        let mut args = Vec::new();
        let mut depth = 0usize;
        let mut start = 0usize;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    args.push(rewrite_type_str(
                        &inner[start..idx],
                        own_prefix,
                        own,
                        aliases,
                    ));
                    start = idx + 1;
                }
                _ => {}
            }
        }
        args.push(rewrite_type_str(&inner[start..], own_prefix, own, aliases));
        return format!("{rewritten_base}<{}>", args.join(", "));
    }
    rewrite_base_type_name(trimmed, own_prefix, own, aliases)
}

fn rewrite_base_type_name(
    name: &str,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
) -> String {
    if let Some((alias, member)) = name.split_once('.') {
        if !member.contains('.') {
            if let Some(exp) = aliases.get(alias) {
                if let Some(canon) = exp.lookup_type(member) {
                    return canon.to_owned();
                }
            }
        }
        return name.to_owned();
    }
    if !own_prefix.is_empty() && own.has_type(name) {
        format!("{own_prefix}{name}")
    } else {
        name.to_owned()
    }
}

fn rewrite_expr(
    expr: &Expr,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
    shadowed: &HashSet<String>,
) -> Expr {
    match expr {
        Expr::Literal(_) | Expr::Hole(_) | Expr::Raw(_) => expr.clone(),
        Expr::Ident(name) => {
            if !own_prefix.is_empty() && !shadowed.contains(name) && !own.functions.contains(name) {
                if let Some(ename) = own.unique_variant(name) {
                    return Expr::FieldAccess {
                        target: Box::new(Expr::Ident(format!("{own_prefix}{ename}"))),
                        field: name.clone(),
                    };
                }
            }
            expr.clone()
        }
        Expr::BinaryOp { left, op, right } => Expr::BinaryOp {
            left: Box::new(rewrite_expr(left, own_prefix, own, aliases, shadowed)),
            op: op.clone(),
            right: Box::new(rewrite_expr(right, own_prefix, own, aliases, shadowed)),
        },
        Expr::UnaryOp { op, operand } => Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(rewrite_expr(operand, own_prefix, own, aliases, shadowed)),
        },
        Expr::Let { name, value } => Expr::Let {
            name: name.clone(),
            value: Box::new(rewrite_expr(value, own_prefix, own, aliases, shadowed)),
        },
        Expr::Block { statements, tail } => {
            let mut block_shadowed = shadowed.clone();
            let mut new_stmts = Vec::with_capacity(statements.len());
            for stmt in statements {
                match stmt {
                    Expr::Let { name, value } => {
                        let new_val =
                            rewrite_expr(value, own_prefix, own, aliases, &block_shadowed);
                        block_shadowed.insert(name.clone());
                        new_stmts.push(Expr::Let {
                            name: name.clone(),
                            value: Box::new(new_val),
                        });
                    }
                    other => new_stmts.push(rewrite_expr(
                        other,
                        own_prefix,
                        own,
                        aliases,
                        &block_shadowed,
                    )),
                }
            }
            let new_tail = tail
                .as_ref()
                .map(|t| Box::new(rewrite_expr(t, own_prefix, own, aliases, &block_shadowed)));
            Expr::Block {
                statements: new_stmts,
                tail: new_tail,
            }
        }
        Expr::Call { callee, args } => {
            let new_args = args
                .iter()
                .map(|a| rewrite_expr(a, own_prefix, own, aliases, shadowed))
                .collect();
            let new_callee = rewrite_callee(callee, own_prefix, own, aliases, shadowed);
            Expr::Call {
                callee: Box::new(new_callee),
                args: new_args,
            }
        }
        Expr::FieldAccess { target, field } => {
            // 3-segment: A.Enum.Var (or A.Eff.op)
            if let Expr::FieldAccess {
                target: inner_target,
                field: member,
            } = target.as_ref()
            {
                if let Expr::Ident(alias) = inner_target.as_ref() {
                    if !shadowed.contains(alias) {
                        if let Some(exp) = aliases.get(alias) {
                            if let Some(canon) =
                                exp.enums.get(member).or_else(|| exp.effects.get(member))
                            {
                                return Expr::FieldAccess {
                                    target: Box::new(Expr::Ident(canon.clone())),
                                    field: field.clone(),
                                };
                            }
                            return expr.clone();
                        }
                    }
                }
            }
            // 2-segment: A.Var or own Enum.Var / Eff.op
            if let Expr::Ident(first) = target.as_ref() {
                if !shadowed.contains(first) {
                    if let Some(exp) = aliases.get(first) {
                        if let Some(canon_enum) = exp.unique_variant_enum(field) {
                            return Expr::FieldAccess {
                                target: Box::new(Expr::Ident(canon_enum)),
                                field: field.clone(),
                            };
                        }
                        return expr.clone();
                    }
                    if !own_prefix.is_empty()
                        && (own.enums.contains_key(first) || own.effects.contains(first))
                    {
                        return Expr::FieldAccess {
                            target: Box::new(Expr::Ident(format!("{own_prefix}{first}"))),
                            field: field.clone(),
                        };
                    }
                }
            }
            Expr::FieldAccess {
                target: Box::new(rewrite_expr(target, own_prefix, own, aliases, shadowed)),
                field: field.clone(),
            }
        }
        Expr::RecordInit { ty_name, fields } => {
            let new_ty_name = ty_name
                .as_ref()
                .map(|raw| rewrite_base_type_name(raw, own_prefix, own, aliases));
            Expr::RecordInit {
                ty_name: new_ty_name,
                fields: fields
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            rewrite_expr(v, own_prefix, own, aliases, shadowed),
                        )
                    })
                    .collect(),
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => Expr::RecordUpdate {
            ty_name: ty_name
                .as_ref()
                .map(|raw| rewrite_base_type_name(raw, own_prefix, own, aliases)),
            base: Box::new(rewrite_expr(base, own_prefix, own, aliases, shadowed)),
            updates: updates
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        rewrite_expr(v, own_prefix, own, aliases, shadowed),
                    )
                })
                .collect(),
        },
        Expr::Match { target, arms } => Expr::Match {
            target: Box::new(rewrite_expr(target, own_prefix, own, aliases, shadowed)),
            arms: arms
                .iter()
                .map(|arm| {
                    let mut arm_shadowed = shadowed.clone();
                    let new_pattern =
                        rewrite_pattern(&arm.pattern, own_prefix, own, aliases, &mut arm_shadowed);
                    let new_body = rewrite_expr(&arm.body, own_prefix, own, aliases, &arm_shadowed);
                    MatchArm {
                        pattern: new_pattern,
                        body: new_body,
                    }
                })
                .collect(),
        },
        Expr::ListLit(elems) => Expr::ListLit(
            elems
                .iter()
                .map(|elem| rewrite_expr(elem, own_prefix, own, aliases, shadowed))
                .collect(),
        ),
        Expr::Index { target, index } => Expr::Index {
            target: Box::new(rewrite_expr(target, own_prefix, own, aliases, shadowed)),
            index: Box::new(rewrite_expr(index, own_prefix, own, aliases, shadowed)),
        },
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = rewrite_expr(start, own_prefix, own, aliases, shadowed);
            let new_end = rewrite_expr(end, own_prefix, own, aliases, shadowed);
            let mut body_shadowed = shadowed.clone();
            body_shadowed.insert(var.clone());
            let new_body = rewrite_expr(body, own_prefix, own, aliases, &body_shadowed);
            Expr::Forall {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            }
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let new_start = rewrite_expr(start, own_prefix, own, aliases, shadowed);
            let new_end = rewrite_expr(end, own_prefix, own, aliases, shadowed);
            let mut body_shadowed = shadowed.clone();
            body_shadowed.insert(var.clone());
            let new_body = rewrite_expr(body, own_prefix, own, aliases, &body_shadowed);
            Expr::Exists {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            }
        }
    }
}

fn rewrite_callee(
    callee: &Expr,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
    shadowed: &HashSet<String>,
) -> Expr {
    match callee {
        Expr::FieldAccess { target, field } => {
            // 3-segment: A.E.op(...) or A.Enum.Var(...)
            if let Expr::FieldAccess {
                target: inner_target,
                field: member,
            } = target.as_ref()
            {
                if let Expr::Ident(alias) = inner_target.as_ref() {
                    if !shadowed.contains(alias) {
                        if let Some(exp) = aliases.get(alias) {
                            if let Some(canon) =
                                exp.effects.get(member).or_else(|| exp.enums.get(member))
                            {
                                return Expr::FieldAccess {
                                    target: Box::new(Expr::Ident(canon.clone())),
                                    field: field.clone(),
                                };
                            }
                            return callee.clone();
                        }
                    }
                }
            }
            // 2-segment: A.fn(...), A.Var(...), or own Eff.op(...)/Enum.Var(...)
            if let Expr::Ident(first) = target.as_ref() {
                if !shadowed.contains(first) {
                    if let Some(exp) = aliases.get(first) {
                        if let Some(canon_fn) = exp.functions.get(field) {
                            return Expr::Ident(canon_fn.clone());
                        }
                        if let Some(canon_enum) = exp.unique_variant_enum(field) {
                            return Expr::FieldAccess {
                                target: Box::new(Expr::Ident(canon_enum)),
                                field: field.clone(),
                            };
                        }
                        return callee.clone();
                    }
                    if !own_prefix.is_empty()
                        && (own.effects.contains(first) || own.enums.contains_key(first))
                    {
                        return Expr::FieldAccess {
                            target: Box::new(Expr::Ident(format!("{own_prefix}{first}"))),
                            field: field.clone(),
                        };
                    }
                }
            }
            Expr::FieldAccess {
                target: Box::new(rewrite_expr(target, own_prefix, own, aliases, shadowed)),
                field: field.clone(),
            }
        }
        Expr::Ident(name) => {
            if !shadowed.contains(name) && !own_prefix.is_empty() {
                if own.functions.contains(name) {
                    return Expr::Ident(format!("{own_prefix}{name}"));
                }
                if let Some(ename) = own.unique_variant(name) {
                    return Expr::FieldAccess {
                        target: Box::new(Expr::Ident(format!("{own_prefix}{ename}"))),
                        field: name.clone(),
                    };
                }
            }
            callee.clone()
        }
        other => rewrite_expr(other, own_prefix, own, aliases, shadowed),
    }
}

fn rewrite_pattern(
    pattern: &Pattern,
    own_prefix: &str,
    own: &OwnSymbols,
    aliases: &HashMap<String, &ExportedSymbols>,
    bound: &mut HashSet<String>,
) -> Pattern {
    match pattern {
        Pattern::Wildcard | Pattern::Literal(_) => pattern.clone(),
        Pattern::Ident(name) => {
            bound.insert(name.clone());
            pattern.clone()
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let new_enum_name = match enum_name {
                Some(raw) => {
                    if let Some((alias, en)) = raw.split_once('.') {
                        if !en.contains('.') {
                            if let Some(exp) = aliases.get(alias) {
                                if let Some(canon) = exp.enums.get(en) {
                                    Some(canon.clone())
                                } else {
                                    Some(raw.clone())
                                }
                            } else {
                                Some(raw.clone())
                            }
                        } else {
                            Some(raw.clone())
                        }
                    } else if !own.enums.contains_key(raw) {
                        if let Some(exp) = aliases.get(raw) {
                            exp.unique_variant_enum(variant_name)
                                .or_else(|| Some(raw.clone()))
                        } else {
                            Some(raw.clone())
                        }
                    } else if !own_prefix.is_empty() {
                        Some(format!("{own_prefix}{raw}"))
                    } else {
                        Some(raw.clone())
                    }
                }
                None => {
                    if !own_prefix.is_empty() {
                        own.unique_variant(variant_name)
                            .map(|ename| format!("{own_prefix}{ename}"))
                    } else {
                        None
                    }
                }
            };
            let new_fields = fields
                .iter()
                .map(|f| rewrite_pattern(f, own_prefix, own, aliases, bound))
                .collect();
            Pattern::Variant {
                enum_name: new_enum_name,
                variant_name: variant_name.clone(),
                fields: new_fields,
            }
        }
    }
}

pub fn parse_expr(source: &str) -> Result<Expr, ParseError> {
    parse_expr_inner(source, true)
}

/// Parse a standalone expression strictly, returning an actionable `ParseError`
/// instead of falling back to `Expr::Raw` for malformed `if` or `match` syntax.
pub fn parse_strict_expr(source: &str) -> Result<Expr, ParseError> {
    parse_expr_inner(source, false)
}

fn parse_expr_inner(source: &str, allow_legacy_raw: bool) -> Result<Expr, ParseError> {
    let mut parser = Parser::new(source);
    parser.skip_whitespace();
    parser.check_unterminated_comment()?;

    let start_offset = parser.offset;
    if let Ok(expr) = parser.parse_expression() {
        parser.skip_whitespace();
        parser.check_unterminated_comment()?;
        if parser.is_at_end() {
            return Ok(expr);
        }
    }
    parser.check_unterminated_comment()?;

    parser.offset = start_offset;
    if parser.peek_char() == Some('{') {
        parser.bump_char();
        if let Ok(body) = parser.parse_block_contents() {
            if parser.consume_char('}') {
                parser.skip_whitespace();
                parser.check_unterminated_comment()?;
                if parser.is_at_end() {
                    return Ok(body);
                }
            }
        }
        parser.check_unterminated_comment()?;
    }

    parser.offset = start_offset;
    let starts_with_let = parser.starts_word("let");
    let block_result = parser.parse_block_contents();
    if !allow_legacy_raw && starts_with_let {
        if let Err(err) = &block_result {
            return Err(err.clone());
        }
    }
    if let Ok(block) = block_result {
        parser.skip_whitespace();
        parser.check_unterminated_comment()?;
        if parser.is_at_end() {
            return Ok(block);
        }
    }
    parser.check_unterminated_comment()?;

    let trimmed = source.trim();
    if allow_legacy_raw
        && ((trimmed.starts_with("if ") && trimmed.contains('{'))
            || (trimmed.starts_with("match ") && trimmed.contains('{')))
    {
        Ok(Expr::Raw(trimmed.to_owned()))
    } else {
        parser.offset = start_offset;
        let expr = parser
            .parse_expression()
            .map_err(|err| parser.check_unterminated_comment().err().unwrap_or(err))?;
        parser.skip_whitespace();
        parser.check_unterminated_comment()?;
        if !parser.is_at_end() {
            return Err(parser.error("expected end of input"));
        }
        Ok(expr)
    }
}

struct Parser<'a> {
    source: &'a str,
    offset: usize,
    allow_record_init: bool,
    unterminated_block_comment: Option<usize>,
}

impl<'a> Parser<'a> {
    fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
        self.expect_word("import")?;
        self.skip_whitespace();
        if self.peek_char() != Some('"') {
            return Err(self.error("expected string literal path after `import`"));
        }
        let path_start = self.offset;
        let path = match self.parse_string()? {
            Expr::Literal(Literal::String(value)) => value,
            _ => unreachable!("parse_string always returns Expr::Literal(Literal::String(_))"),
        };
        if path.trim().is_empty() {
            self.offset = path_start;
            return Err(self.error("import path cannot be empty"));
        }
        let alias = if self.starts_word("as") {
            self.expect_word("as")?;
            self.skip_whitespace();
            let alias_start = self.offset;
            if !matches!(self.peek_char(), Some(ch) if ch == '_' || ch.is_ascii_alphabetic()) {
                return Err(self.error_at(
                    alias_start,
                    "import alias must start with an ASCII letter or `_`",
                ));
            }
            let ident = self.parse_ident()?;
            if ident == "_" {
                return Err(self.error_at(alias_start, "import alias cannot be `_`"));
            }
            if matches!(
                ident.as_str(),
                "import"
                    | "as"
                    | "type"
                    | "effect"
                    | "fn"
                    | "ghost"
                    | "with"
                    | "requires"
                    | "ensures"
                    | "invariant"
                    | "let"
                    | "return"
                    | "if"
                    | "else"
                    | "match"
                    | "true"
                    | "false"
                    | "is"
                    | "in"
                    | "forall"
                    | "exists"
                    | "self"
                    | "result"
            ) {
                return Err(self.error_at(
                    alias_start,
                    format!("import alias cannot be reserved keyword `{ident}`"),
                ));
            }
            Some(ident)
        } else {
            None
        };
        self.consume_char(';');
        Ok(ImportDecl { path, alias })
    }

    fn parse_type_definition(&mut self) -> Result<TypeDef, ParseError> {
        self.expect_word("type")?;
        let name = self.parse_ident()?;
        self.expect_char('=')?;
        if !self.consume_char('{') {
            return self.parse_enum_type_definition(name);
        }
        let mut fields = Vec::new();
        if !self.consume_char('}') {
            loop {
                let field_name = self.parse_ident()?;
                self.expect_char(':')?;
                let ty = self.parse_type()?;
                fields.push(FieldDef {
                    name: field_name,
                    ty,
                });
                if self.consume_char('}') {
                    break;
                }
                self.expect_char(',')?;
                if self.consume_char('}') {
                    break;
                }
            }
        }
        let invariants = if self.starts_word("invariant") {
            self.expect_word("invariant")?;
            self.parse_contract_block()?
        } else {
            Vec::new()
        };
        Ok(TypeDef::Record {
            name,
            fields,
            invariants,
        })
    }

    fn parse_enum_type_definition(&mut self, name: String) -> Result<TypeDef, ParseError> {
        self.consume_char('|');
        let mut variants = Vec::new();
        loop {
            let variant_name = self.parse_ident()?;
            let mut fields = Vec::new();
            if self.consume_char('(') && !self.consume_char(')') {
                loop {
                    let field_name = self.parse_ident()?;
                    self.expect_char(':')?;
                    fields.push(FieldDef {
                        name: field_name,
                        ty: self.parse_type()?,
                    });
                    if !self.consume_char(',') {
                        break;
                    }
                }
                self.expect_char(')')?;
            }
            variants.push(VariantDef {
                name: variant_name,
                fields,
            });
            if !self.consume_char('|') {
                break;
            }
        }
        Ok(TypeDef::Enum { name, variants })
    }

    fn new(source: &'a str) -> Self {
        Self {
            source,
            offset: 0,
            allow_record_init: true,
            unterminated_block_comment: None,
        }
    }

    fn parse_ghost_function(&mut self) -> Result<FunctionDecl, ParseError> {
        self.expect_word("ghost")?;
        self.parse_function(true)
    }

    fn parse_function(&mut self, is_ghost: bool) -> Result<FunctionDecl, ParseError> {
        self.expect_word("fn")?;
        let name = self.parse_ident()?;
        self.expect_char('(')?;
        let mut params = Vec::new();
        self.skip_whitespace();
        if self.peek_char() != Some(')') {
            loop {
                let param_name = self.parse_ident()?;
                self.expect_char(':')?;
                let ty = self.parse_type()?;
                params.push(FunctionParam {
                    name: param_name,
                    ty,
                });
                self.skip_whitespace();
                if self.peek_char() != Some(',') {
                    break;
                }
                self.bump_char();
            }
        }
        self.expect_char(')')?;
        self.expect_text("->")?;
        let return_type = self.parse_type()?;
        let mut effects = Vec::new();
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        loop {
            if self.starts_word("with") {
                if is_ghost {
                    return Err(self.error("ghost function cannot declare `with [...]` effects"));
                }
                self.expect_word("with")?;
                self.expect_char('[')?;
                if !self.consume_char(']') {
                    loop {
                        let mut eff_name = self.parse_ident()?;
                        if self.consume_char('.') {
                            eff_name.push('.');
                            eff_name.push_str(&self.parse_ident()?);
                        }
                        effects.push(eff_name);
                        if !self.consume_char(',') {
                            break;
                        }
                    }
                    self.expect_char(']')?;
                }
            } else if self.starts_word("requires") {
                self.expect_word("requires")?;
                requires.extend(self.parse_contract_block()?);
            } else if self.starts_word("ensures") {
                self.expect_word("ensures")?;
                ensures.extend(self.parse_contract_block()?);
            } else {
                break;
            }
        }
        self.expect_char('{')?;
        let body_start = self.offset;
        let parsed_body = self
            .parse_block_contents()
            .and_then(|body| self.expect_char('}').map(|()| body));
        let body = match parsed_body {
            Ok(body) => body,
            Err(error) => {
                self.offset = body_start;
                let raw = self.capture_block_contents()?;
                if !raw.contains("match ") && !raw.contains("if ") {
                    return Err(error);
                }
                Expr::Raw(raw.trim().to_owned())
            }
        };
        Ok(FunctionDecl {
            name,
            params,
            return_type,
            effects,
            requires,
            ensures,
            body,
            is_ghost,
        })
    }

    fn capture_block_contents(&mut self) -> Result<String, ParseError> {
        let start = self.offset;
        let mut depth = 1usize;
        while !self.is_at_end() {
            if self.source[self.offset..].starts_with("//") {
                self.offset += 2;
                while !matches!(self.peek_char(), None | Some('\n')) {
                    self.bump_char();
                }
                continue;
            }
            if self.source[self.offset..].starts_with("/*") {
                let comment_start = self.offset;
                self.offset += 2;
                while !self.is_at_end() && !self.source[self.offset..].starts_with("*/") {
                    self.bump_char();
                }
                if self.is_at_end() {
                    return Err(self.error_at(comment_start, "unterminated block comment `/*`"));
                }
                self.offset += 2;
                continue;
            }
            if self.peek_char() == Some('"') {
                self.bump_char();
                loop {
                    match self.bump_char() {
                        Some('\\') => {
                            if self.bump_char().is_none() {
                                return Err(self.error("unterminated string literal"));
                            }
                        }
                        Some('"') => break,
                        Some(_) => {}
                        None => return Err(self.error("unterminated string literal")),
                    }
                }
                continue;
            }

            match self.bump_char() {
                Some('{') => depth += 1,
                Some('}') => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(self.source[start..self.offset - 1].to_owned());
                    }
                }
                Some(_) => {}
                None => break,
            }
        }
        Err(self.error("expected `}`"))
    }

    fn parse_contract_block(&mut self) -> Result<Vec<Expr>, ParseError> {
        self.expect_char('{')?;
        let mut clauses = Vec::new();
        if !self.consume_char('}') {
            loop {
                clauses.push(self.parse_expression()?);
                if !self.consume_char(',') {
                    break;
                }
                if self.consume_char('}') {
                    return Ok(clauses);
                }
            }
            self.expect_char('}')?;
        }
        Ok(clauses)
    }

    fn parse_effect(&mut self) -> Result<EffectDecl, ParseError> {
        self.expect_word("effect")?;
        let name = self.parse_ident()?;
        self.expect_char('{')?;
        let mut operations = Vec::new();

        loop {
            self.skip_whitespace();
            if self.consume_char('}') {
                break;
            }

            self.expect_word("fn")?;
            let operation_name = self.parse_ident()?;
            self.expect_char('(')?;
            let params = self.parse_params()?;
            self.expect_char(')')?;
            if !self.consume_char(':') {
                self.expect_text("->")?;
            }
            let return_type = self.parse_type()?;
            self.consume_char(';');
            operations.push(EffectOp {
                name: operation_name,
                params,
                return_type,
            });
        }

        Ok(EffectDecl { name, operations })
    }

    fn parse_params(&mut self) -> Result<Vec<FunctionParam>, ParseError> {
        let mut params = Vec::new();
        self.skip_whitespace();
        if self.peek_char() == Some(')') {
            return Ok(params);
        }

        loop {
            let name = self.parse_ident()?;
            self.expect_char(':')?;
            let ty = self.parse_type()?;
            params.push(FunctionParam { name, ty });
            if !self.consume_char(',') {
                break;
            }
        }
        Ok(params)
    }

    fn parse_block_contents(&mut self) -> Result<Expr, ParseError> {
        let mut statements = Vec::new();
        let tail = loop {
            self.skip_whitespace();
            if self.peek_char() == Some('}') {
                break None;
            }
            if self.starts_word("return") {
                self.expect_word("return")?;
                let value = self.parse_expression()?;
                self.consume_char(';');
                self.skip_whitespace();
                if self.peek_char() != Some('}') {
                    return Err(self.error("expected `}` after return value"));
                }
                break Some(Box::new(value));
            }
            if self.starts_word("let") {
                self.expect_word("let")?;
                let name = self.parse_ident()?;
                self.expect_char('=')?;
                let value = self.parse_expression()?;
                self.expect_char(';')?;
                statements.push(Expr::Let {
                    name,
                    value: Box::new(value),
                });
                continue;
            }

            let expr = self.parse_expression()?;
            if self.consume_char(';') {
                statements.push(expr);
            } else {
                break Some(Box::new(expr));
            }
        };

        if statements.is_empty() {
            if let Some(tail) = tail {
                return Ok(*tail);
            }
        }
        Ok(Expr::Block { statements, tail })
    }

    fn parse_expression(&mut self) -> Result<Expr, ParseError> {
        self.parse_implication()
    }

    fn parse_implication(&mut self) -> Result<Expr, ParseError> {
        let left = self.parse_logical_or()?;
        if self.consume_text("=>") {
            return Ok(Expr::BinaryOp {
                left: Box::new(left),
                op: BinaryOperator::Implies,
                right: Box::new(self.parse_implication()?),
            });
        }
        Ok(left)
    }

    fn parse_logical_or(&mut self) -> Result<Expr, ParseError> {
        let mut expression = self.parse_logical_and()?;
        while self.consume_text("||") {
            expression = Expr::BinaryOp {
                left: Box::new(expression),
                op: BinaryOperator::Or,
                right: Box::new(self.parse_logical_and()?),
            };
        }
        Ok(expression)
    }

    fn parse_logical_and(&mut self) -> Result<Expr, ParseError> {
        let mut expression = self.parse_comparison()?;
        while self.consume_text("&&") {
            expression = Expr::BinaryOp {
                left: Box::new(expression),
                op: BinaryOperator::And,
                right: Box::new(self.parse_comparison()?),
            };
        }
        Ok(expression)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_additive()?;
        let op = if self.consume_text(">=") {
            Some(BinaryOperator::GreaterThanOrEqual)
        } else if self.consume_text("<=") {
            Some(BinaryOperator::LessThanOrEqual)
        } else if self.consume_text("==") {
            Some(BinaryOperator::Equal)
        } else if self.consume_text("!=") {
            Some(BinaryOperator::NotEqual)
        } else if self.consume_char('>') {
            Some(BinaryOperator::GreaterThan)
        } else if self.consume_char('<') {
            Some(BinaryOperator::LessThan)
        } else if self.starts_word("is") {
            self.expect_word("is")?;
            Some(BinaryOperator::Is)
        } else {
            None
        };
        if let Some(op) = op {
            let right = self.parse_additive()?;
            expr = Expr::BinaryOp {
                left: Box::new(expr),
                op,
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_multiplicative()?;
        loop {
            let op = if self.consume_char('+') {
                BinaryOperator::Add
            } else if self.consume_char('-') {
                BinaryOperator::Subtract
            } else {
                break;
            };
            let right = self.parse_multiplicative()?;
            expr = Expr::BinaryOp {
                left: Box::new(expr),
                op,
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_unary()?;
        loop {
            let op = if self.consume_char('*') {
                BinaryOperator::Multiply
            } else if self.consume_char('/') {
                BinaryOperator::Divide
            } else if self.consume_char('%') {
                BinaryOperator::Modulo
            } else {
                break;
            };
            let right = self.parse_unary()?;
            expr = Expr::BinaryOp {
                left: Box::new(expr),
                op,
                right: Box::new(right),
            };
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        if self.consume_char('-') {
            return Ok(Expr::UnaryOp {
                op: UnaryOperator::Negate,
                operand: Box::new(self.parse_unary()?),
            });
        }
        if self.consume_char('!') {
            return Ok(Expr::UnaryOp {
                op: UnaryOperator::Not,
                operand: Box::new(self.parse_unary()?),
            });
        }
        self.parse_call()
    }

    fn parse_call(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_primary()?;
        loop {
            self.skip_whitespace();
            if self.consume_char('(') {
                let mut args = Vec::new();
                if !self.consume_char(')') {
                    loop {
                        args.push(self.parse_expression()?);
                        if self.consume_char(')') {
                            break;
                        }
                        self.expect_separator(SeparatorSite::CallArgument)?;
                    }
                }
                expr = Expr::Call {
                    callee: Box::new(expr),
                    args,
                };
            } else if self.consume_char('[') {
                let index = self.parse_expression()?;
                self.expect_char(']')?;
                expr = Expr::Index {
                    target: Box::new(expr),
                    index: Box::new(index),
                };
            } else if !self.source[self.offset..].starts_with("..") && self.consume_char('.') {
                let field = self.parse_ident()?;
                if self.allow_record_init
                    && matches!(&expr, Expr::Ident(_))
                    && self.consume_char('{')
                {
                    let alias = match expr {
                        Expr::Ident(name) => name,
                        _ => unreachable!(),
                    };
                    expr = self.parse_record_init_or_update(format!("{alias}.{field}"))?;
                } else {
                    expr = Expr::FieldAccess {
                        target: Box::new(expr),
                        field,
                    };
                }
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        self.skip_whitespace();
        if self.consume_char('?') {
            return self.parse_ident().map(Expr::Hole);
        }
        if self.starts_word("match") {
            return self.parse_match();
        }
        if self.starts_word("if") {
            return self.parse_if_expr();
        }
        if self.starts_word("forall") {
            return self.parse_quantifier(true);
        }
        if self.starts_word("exists") {
            return self.parse_quantifier(false);
        }
        if self.consume_char('[') {
            let mut elems = Vec::new();
            if !self.consume_char(']') {
                loop {
                    elems.push(self.parse_expression()?);
                    if self.consume_char(']') {
                        break;
                    }
                    self.expect_char(',')?;
                    if self.consume_char(']') {
                        break;
                    }
                }
            }
            return Ok(Expr::ListLit(elems));
        }
        if self.consume_char('(') {
            if self.consume_char(')') {
                return Ok(Expr::Literal(Literal::Unit));
            }
            let expr = self.parse_expression()?;
            self.skip_whitespace();
            if self.peek_char() == Some(',') {
                return Err(self.error(
                    "tuple expressions are not supported in Axiom; for multi-value matching, use nested `match a { ... => match b { ... } }`",
                ));
            }
            self.expect_char(')')?;
            return Ok(expr);
        }
        if self.peek_char() == Some('{') {
            return self.parse_brace_expr();
        }
        if self.peek_char() == Some('"') {
            return self.parse_string();
        }
        if matches!(self.peek_char(), Some(ch) if ch.is_ascii_digit()) {
            return self.parse_number();
        }
        if matches!(self.peek_char(), Some(ch) if ch == '_' || ch.is_ascii_alphabetic()) {
            let ident = self.parse_ident()?;
            return match ident.as_str() {
                "true" => Ok(Expr::Literal(Literal::Bool(true))),
                "false" => Ok(Expr::Literal(Literal::Bool(false))),
                _ if self.allow_record_init && self.consume_char('{') => {
                    self.parse_record_init_or_update(ident)
                }
                _ => Ok(Expr::Ident(ident)),
            };
        }
        match self.peek_char() {
            Some(ch) => Err(self.error(format!("unexpected token `{ch}`"))),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn parse_match(&mut self) -> Result<Expr, ParseError> {
        self.expect_word("match")?;
        let previous_allow_record_init = self.allow_record_init;
        self.allow_record_init = false;
        let target = self.parse_expression();
        self.allow_record_init = previous_allow_record_init;
        let target = target?;
        self.expect_char('{')?;

        let mut arms = Vec::new();
        if !self.consume_char('}') {
            loop {
                let pattern = self.parse_pattern()?;
                self.expect_text("=>")?;
                let body = self.parse_expression()?;
                arms.push(MatchArm { pattern, body });
                if self.consume_char('}') {
                    break;
                }
                self.expect_separator(SeparatorSite::MatchArm)?;
                if self.consume_char('}') {
                    break;
                }
            }
        }
        Ok(Expr::Match {
            target: Box::new(target),
            arms,
        })
    }

    fn parse_quantifier(&mut self, is_forall: bool) -> Result<Expr, ParseError> {
        let keyword = if is_forall { "forall" } else { "exists" };
        self.expect_word(keyword)?;
        let var = self.parse_ident()?;
        self.expect_word("in")?;
        let previous_allow_record_init = self.allow_record_init;
        self.allow_record_init = false;
        let range_res = (|| {
            let start = self.parse_expression()?;
            self.expect_text("..")?;
            let end = self.parse_expression()?;
            Ok((start, end))
        })();
        self.allow_record_init = previous_allow_record_init;
        let (start, end) = range_res?;
        self.expect_char('{')?;
        let body = self.parse_expression()?;
        self.expect_char('}')?;
        if is_forall {
            Ok(Expr::Forall {
                var,
                start: Box::new(start),
                end: Box::new(end),
                body: Box::new(body),
            })
        } else {
            Ok(Expr::Exists {
                var,
                start: Box::new(start),
                end: Box::new(end),
                body: Box::new(body),
            })
        }
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ParseError> {
        let start_offset = self.offset;
        self.expect_word("if")?;
        let previous_allow_record_init = self.allow_record_init;
        self.allow_record_init = false;
        let condition = self.parse_expression();
        self.allow_record_init = previous_allow_record_init;
        let condition = match condition {
            Ok(expr) => expr,
            Err(err) => {
                self.offset = start_offset;
                return Err(err);
            }
        };

        if self.starts_word("then") {
            let err = self.error(
                "expected `{` after `if` condition (Axiom uses `if cond { a } else { b }`, not `then`)",
            );
            self.offset = start_offset;
            return Err(err);
        }

        let then_branch = match self.parse_if_branch() {
            Ok(expr) => expr,
            Err(err) => {
                self.offset = start_offset;
                return Err(err);
            }
        };

        if !self.starts_word("else") {
            let err = self.error("expected `else` for pure `if` expression");
            self.offset = start_offset;
            return Err(err);
        }
        self.expect_word("else")?;

        let else_branch = if self.starts_word("if") {
            self.parse_if_expr()
        } else if self.peek_char() == Some('{') {
            self.parse_if_branch()
        } else {
            Err(self.error("expected `if` or `{` after `else`"))
        };
        let else_branch = match else_branch {
            Ok(expr) => expr,
            Err(err) => {
                self.offset = start_offset;
                return Err(err);
            }
        };

        Ok(Expr::Match {
            target: Box::new(condition),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Literal(Literal::Bool(true)),
                    body: then_branch,
                },
                MatchArm {
                    pattern: Pattern::Literal(Literal::Bool(false)),
                    body: else_branch,
                },
            ],
        })
    }

    fn parse_if_branch(&mut self) -> Result<Expr, ParseError> {
        let previous_allow_record_init = self.allow_record_init;
        self.allow_record_init = true;
        let result = self.parse_brace_expr();
        self.allow_record_init = previous_allow_record_init;
        result
    }

    fn parse_brace_expr(&mut self) -> Result<Expr, ParseError> {
        self.expect_char('{')?;
        if self.consume_text("...") {
            let base = self.parse_expression()?;
            let updates = if self.consume_char('}') {
                Vec::new()
            } else {
                self.expect_separator(SeparatorSite::RecordField)?;
                self.parse_record_fields()?
            };
            Ok(Expr::RecordUpdate {
                ty_name: None,
                base: Box::new(base),
                updates,
            })
        } else {
            let block = self.parse_block_contents()?;
            self.expect_char('}')?;
            Ok(block)
        }
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ParseError> {
        self.skip_whitespace();
        if self.consume_char('(') {
            self.expect_char(')')?;
            return Ok(Pattern::Literal(Literal::Unit));
        }
        if self.peek_char() == Some('"') {
            let expr = self.parse_string()?;
            return self.parse_literal_pattern_from_expr(expr);
        }
        if self.peek_char() == Some('-')
            && self.source[self.offset + 1..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_digit())
        {
            let expr = self.parse_number_with_sign(true)?;
            return self.parse_literal_pattern_from_expr(expr);
        }
        if matches!(self.peek_char(), Some(ch) if ch.is_ascii_digit()) {
            let expr = self.parse_number()?;
            return self.parse_literal_pattern_from_expr(expr);
        }
        let first = self.parse_ident()?;
        if first == "_" {
            return Ok(Pattern::Wildcard);
        }
        if first == "true" {
            return Ok(Pattern::Literal(Literal::Bool(true)));
        }
        if first == "false" {
            return Ok(Pattern::Literal(Literal::Bool(false)));
        }

        let (enum_name, variant_name) = if self.consume_char('.') {
            let second = self.parse_ident()?;
            if self.consume_char('.') {
                let third = self.parse_ident()?;
                (Some(format!("{first}.{second}")), third)
            } else {
                (Some(first), second)
            }
        } else if first.starts_with(|ch: char| ch.is_ascii_uppercase()) {
            (None, first)
        } else {
            return Ok(Pattern::Ident(first));
        };

        let mut fields = Vec::new();
        if self.consume_char('(') && !self.consume_char(')') {
            loop {
                fields.push(self.parse_pattern()?);
                if !self.consume_char(',') {
                    break;
                }
            }
            self.expect_char(')')?;
        }
        self.skip_whitespace();
        if self.peek_char() == Some('{') {
            return Err(self.error(
                "record pattern destructuring (`Type { field }`) is not supported in `match`; access record fields directly with dot syntax (e.g. `v.field`)",
            ));
        }
        Ok(Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        })
    }

    fn parse_literal_pattern_from_expr(&self, expr: Expr) -> Result<Pattern, ParseError> {
        match expr {
            Expr::Literal(literal) => Ok(Pattern::Literal(literal)),
            _ => Err(self.error("expected literal pattern")),
        }
    }

    fn parse_record_init_or_update(&mut self, ty_name: String) -> Result<Expr, ParseError> {
        if self.consume_text("...") {
            let base = self.parse_expression()?;
            let updates = if self.consume_char('}') {
                Vec::new()
            } else {
                self.expect_separator(SeparatorSite::RecordField)?;
                self.parse_record_fields()?
            };
            Ok(Expr::RecordUpdate {
                ty_name: Some(ty_name),
                base: Box::new(base),
                updates,
            })
        } else {
            Ok(Expr::RecordInit {
                ty_name: Some(ty_name),
                fields: self.parse_record_fields()?,
            })
        }
    }

    fn parse_record_fields(&mut self) -> Result<Vec<(String, Expr)>, ParseError> {
        let mut fields = Vec::new();
        if self.consume_char('}') {
            return Ok(fields);
        }
        loop {
            let name = self.parse_ident()?;
            self.expect_char(':')?;
            fields.push((name, self.parse_expression()?));
            if self.consume_char('}') {
                break;
            }
            self.expect_separator(SeparatorSite::RecordField)?;
            if self.consume_char('}') {
                break;
            }
        }
        Ok(fields)
    }

    fn parse_string(&mut self) -> Result<Expr, ParseError> {
        self.expect_char('"')?;
        let mut value = String::new();
        loop {
            match self.bump_char() {
                Some('"') => return Ok(Expr::Literal(Literal::String(value))),
                Some('\\') => match self.bump_char() {
                    Some('n') => value.push('\n'),
                    Some('r') => value.push('\r'),
                    Some('t') => value.push('\t'),
                    Some('"') => value.push('"'),
                    Some('\\') => value.push('\\'),
                    Some(ch) => return Err(self.error(format!("unsupported escape `\\{ch}`"))),
                    None => return Err(self.error("unterminated string literal")),
                },
                Some(ch) => value.push(ch),
                None => return Err(self.error("unterminated string literal")),
            }
        }
    }

    fn parse_number(&mut self) -> Result<Expr, ParseError> {
        self.parse_number_with_sign(false)
    }

    fn parse_number_with_sign(&mut self, allow_negative: bool) -> Result<Expr, ParseError> {
        self.skip_whitespace();
        let start = self.offset;
        if allow_negative && self.peek_char() == Some('-') {
            self.bump_char();
        }
        while matches!(self.peek_char(), Some(ch) if ch.is_ascii_digit()) {
            self.bump_char();
        }
        let has_decimal_point =
            self.peek_char() == Some('.') && !self.source[self.offset..].starts_with("..");
        if has_decimal_point {
            self.bump_char();
            while matches!(self.peek_char(), Some(ch) if ch.is_ascii_digit()) {
                self.bump_char();
            }
        }
        let num_text = &self.source[start..self.offset];
        let is_decimal_suffix = matches!(self.peek_char(), Some('d' | 'D' | 'm' | 'M'));
        if is_decimal_suffix {
            self.bump_char();
            let micros = parse_decimal_str_to_micros(num_text).map_err(|msg| self.error(msg))?;
            return Ok(Expr::Literal(Literal::Decimal(micros)));
        }

        if has_decimal_point {
            let value = num_text
                .parse::<f64>()
                .map_err(|_| self.error(format!("invalid number `{num_text}`")))?;
            Ok(Expr::Literal(Literal::Float(value)))
        } else {
            let value = num_text
                .parse::<i64>()
                .map_err(|_| self.error(format!("invalid number `{num_text}`")))?;
            Ok(Expr::Literal(Literal::Int(value)))
        }
    }

    fn parse_type(&mut self) -> Result<Type, ParseError> {
        if self.consume_char('(') {
            self.expect_char(')')?;
            return Ok(Type::Unit);
        }
        let mut name = self.parse_ident()?;
        if self.consume_char('.') {
            name.push('.');
            name.push_str(&self.parse_ident()?);
        }
        let simple_type = match name.as_str() {
            "Int" => Ok(Type::Int),
            "Float" => Ok(Type::Float),
            "Decimal" => Ok(Type::Decimal),
            "Bool" => Ok(Type::Bool),
            "String" => Ok(Type::String),
            _ => Ok(Type::Custom(name.clone())),
        }?;
        if !self.consume_char('<') {
            return Ok(simple_type);
        }

        let mut arguments = Vec::new();
        loop {
            arguments.push(self.parse_type()?);
            if !self.consume_char(',') {
                break;
            }
        }
        self.expect_char('>')?;
        name.push('<');
        name.push_str(
            &arguments
                .iter()
                .map(Self::format_type)
                .collect::<Vec<_>>()
                .join(", "),
        );
        name.push('>');
        Ok(Type::Custom(name))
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

    fn parse_ident(&mut self) -> Result<String, ParseError> {
        self.skip_whitespace();
        let start = self.offset;
        while matches!(self.peek_char(), Some(ch) if ch == '_' || ch.is_ascii_alphanumeric()) {
            self.bump_char();
        }
        if self.offset == start {
            return Err(self.error("expected identifier"));
        }
        Ok(self.source[start..self.offset].to_owned())
    }

    fn expect_word(&mut self, expected: &str) -> Result<(), ParseError> {
        self.expect_text(expected)?;
        if matches!(self.peek_char(), Some(ch) if ch == '_' || ch.is_ascii_alphanumeric()) {
            return Err(self.error(format!("expected keyword `{expected}`")));
        }
        Ok(())
    }

    fn starts_word(&mut self, expected: &str) -> bool {
        self.skip_whitespace();
        let remaining = &self.source[self.offset..];
        remaining.starts_with(expected)
            && !matches!(remaining[expected.len()..].chars().next(), Some(ch) if ch == '_' || ch.is_ascii_alphanumeric())
    }

    fn expect_text(&mut self, expected: &str) -> Result<(), ParseError> {
        self.skip_whitespace();
        if self.source[self.offset..].starts_with(expected) {
            self.offset += expected.len();
            Ok(())
        } else {
            Err(self.error(format!("expected `{expected}`")))
        }
    }

    fn consume_text(&mut self, expected: &str) -> bool {
        self.skip_whitespace();
        if self.source[self.offset..].starts_with(expected) {
            self.offset += expected.len();
            true
        } else {
            false
        }
    }

    fn expect_separator(&mut self, structure: SeparatorSite) -> Result<(), ParseError> {
        if self.consume_char(',') {
            return Ok(());
        }
        if matches!(self.peek_char(), None | Some(')' | ']' | '}')) {
            return Err(self.error("expected a closing delimiter"));
        }
        Err(self.error(structure.message()))
    }

    fn expect_char(&mut self, expected: char) -> Result<(), ParseError> {
        self.skip_whitespace();
        if self.peek_char() == Some(expected) {
            self.bump_char();
            Ok(())
        } else {
            Err(self.error(format!("expected `{expected}`")))
        }
    }

    fn consume_char(&mut self, expected: char) -> bool {
        self.skip_whitespace();
        if self.peek_char() == Some(expected) {
            self.bump_char();
            true
        } else {
            false
        }
    }

    fn skip_whitespace(&mut self) {
        loop {
            while matches!(self.peek_char(), Some(ch) if ch.is_whitespace() || ch == '\u{feff}') {
                self.bump_char();
            }
            if self.source[self.offset..].starts_with("//") {
                self.offset += 2;
                while !matches!(self.peek_char(), None | Some('\n')) {
                    self.bump_char();
                }
                continue;
            }
            if self.source[self.offset..].starts_with("/*") {
                let comment_start = self.offset;
                self.offset += 2;
                while !self.is_at_end() && !self.source[self.offset..].starts_with("*/") {
                    self.bump_char();
                }
                if self.is_at_end() {
                    self.unterminated_block_comment.get_or_insert(comment_start);
                } else {
                    self.offset += 2;
                }
                continue;
            }
            break;
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.source[self.offset..].chars().next()
    }

    fn bump_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.offset += ch.len_utf8();
        Some(ch)
    }

    fn is_at_end(&self) -> bool {
        self.offset == self.source.len()
    }

    fn error_at(&self, offset: usize, message: impl Into<String>) -> ParseError {
        let before = &self.source[..offset];
        let line = before.chars().filter(|ch| *ch == '\n').count() + 1;
        let column = before
            .rsplit_once('\n')
            .map_or(before.chars().count() + 1, |(_, tail)| {
                tail.chars().count() + 1
            });
        ParseError {
            line,
            column,
            message: message.into(),
        }
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        self.error_at(self.offset, message)
    }

    fn check_unterminated_comment(&self) -> Result<(), ParseError> {
        if let Some(comment_start) = self.unterminated_block_comment {
            return Err(self.error_at(comment_start, "unterminated block comment `/*`"));
        }
        Ok(())
    }
}

fn parse_decimal_str_to_micros(s: &str) -> Result<i64, String> {
    let mut parts = s.split('.');
    let whole_str = parts.next().unwrap_or("0");
    let frac_str = parts.next().unwrap_or("");
    if parts.next().is_some() {
        return Err(format!("invalid decimal `{s}`: multiple decimal points"));
    }
    if frac_str.len() > 6 {
        return Err(format!(
            "decimal literal `{s}` exceeds 6 fractional digits (micro-scale precision limit)"
        ));
    }
    let is_negative = whole_str.starts_with('-');
    let whole: i64 = whole_str
        .parse()
        .map_err(|_| format!("invalid decimal `{s}`"))?;
    let mut frac_padded = String::with_capacity(6);
    frac_padded.push_str(frac_str);
    while frac_padded.len() < 6 {
        frac_padded.push('0');
    }
    let frac: i64 = if frac_padded.is_empty() {
        0
    } else {
        frac_padded
            .parse()
            .map_err(|_| format!("invalid decimal `{s}`"))?
    };
    let scaled_whole = whole
        .checked_mul(1_000_000)
        .ok_or_else(|| format!("decimal literal `{s}` overflows 64-bit micro-scale integer"))?;
    if is_negative {
        scaled_whole
            .checked_sub(frac)
            .ok_or_else(|| format!("decimal literal `{s}` overflows 64-bit micro-scale integer"))
    } else {
        scaled_whole
            .checked_add(frac)
            .ok_or_else(|| format!("decimal literal `{s}` overflows 64-bit micro-scale integer"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_literal_rejects_overflow_and_extra_precision() {
        let overflow_err = parse_expr("9223372036855.0d")
            .expect_err("overflowing decimal literal should fail to parse");
        assert!(
            overflow_err.message.contains("overflow"),
            "unexpected error: {overflow_err}"
        );

        let precision_err =
            parse_expr("0.0000009d").expect_err("7-digit fractional decimal should fail");
        assert_eq!(
            precision_err.message,
            "decimal literal `0.0000009` exceeds 6 fractional digits (micro-scale precision limit)"
        );

        let exact = parse_expr("0.000001d").expect("6-digit fractional decimal should parse");
        assert_eq!(exact, Expr::Literal(Literal::Decimal(1)));

        assert!(parse_decimal_str_to_micros("1.2.3").is_err());
        assert_eq!(parse_decimal_str_to_micros("-0.5"), Ok(-500_000));
        assert_eq!(
            parse_decimal_str_to_micros("-9223372036854.775808"),
            Ok(i64::MIN)
        );
    }

    #[test]
    fn unterminated_block_comment_between_functions_errors() {
        let source = "fn a() -> Int { 1 }\n/* unterminated\nfn b() -> Int { 2 }\n";
        let err = parse_module(source).expect_err("unterminated block comment should error");
        assert_eq!(err.message, "unterminated block comment `/*`");
        assert_eq!(err.line, 2);
        assert_eq!(err.column, 1);

        let expr_err =
            parse_expr("1 + /* unterminated").expect_err("unterminated comment in expr errors");
        assert_eq!(expr_err.message, "unterminated block comment `/*`");
    }

    #[test]
    fn match_pattern_supports_negative_numeric_literals() {
        let expr = parse_expr("match x { -1 => 10, _ => 0 }")
            .expect("negative integer match pattern should parse");
        match expr {
            Expr::Match { arms, .. } => {
                assert_eq!(arms[0].pattern, Pattern::Literal(Literal::Int(-1)));
            }
            other => panic!("expected Match expr, got {other:?}"),
        }

        let extra =
            parse_expr("match x { -9223372036854775808 => 1, -1.5d => 2, -1.5 => 3, _ => 0 }")
                .expect("negative min/decimal/float match patterns should parse");
        match extra {
            Expr::Match { arms, .. } => {
                assert_eq!(arms[0].pattern, Pattern::Literal(Literal::Int(i64::MIN)));
                assert_eq!(
                    arms[1].pattern,
                    Pattern::Literal(Literal::Decimal(-1_500_000))
                );
                assert_eq!(arms[2].pattern, Pattern::Literal(Literal::Float(-1.5)));
            }
            other => panic!("expected Match expr, got {other:?}"),
        }
    }
}
