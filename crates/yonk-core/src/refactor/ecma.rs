//! Refactor scanner for TypeScript, TSX and JavaScript (see `scan`).
//!
//! The target is a top-level function of the defining file (`function foo`,
//! `export [default] function foo`, `const foo = (..) => ..`,
//! `const foo = function (..) {..}`). A file is in scope when it is the
//! defining file or imports from it through a relative specifier
//! (`./lib`, `./lib.js`, `./lib/index`) or a bare one that the nearest
//! `tsconfig.json` / `jsconfig.json` maps to it (`paths`, `baseUrl`): named imports (aliased or not),
//! namespace imports (`lib.foo`), `export {foo} from` re-exports and
//! CommonJS `require` (`const {foo} = require('./lib')`,
//! `require('./lib').foo`, `const lib = require('./lib')`).
//!
//! A module that re-exports the target under its name (`export {foo} from`,
//! `export * from`, or `export {foo}` of an imported `foo`) is a barrel:
//! `plan` treats it as another defining module (`Target::via`), so its
//! importers are in scope too.
//!
//! Scopes are not modelled: any other binding of a name that denotes the
//! target, anywhere in the file, refuses the file ([`ScanError::Shadowed`]).

use std::ops::Range;

use tree_sitter::Node;

use super::scan::{dir_of, join, List, ListItem, Scan, ScanError, Target};
use crate::Language;

const VALUE_USE: &str =
    "the function is used as a value here (not called); its callers can't be rewritten";
const NS_VALUE_USE: &str =
    "the module is used as a value here; its uses of the function can't be followed";
const SHORTHAND: &str =
    "the function is used in a shorthand property `{ name }`; write it as `name: name` first";
const REEXPORT_SIG: &str =
    "the function is re-exported here under another name; callers importing it from this module can't be found";
const EXPORT_STAR: &str = "the defining module is re-exported with `export * as` here; modules using the function through it can't be found";
const OTHER_STAR: &str = "this module also re-exports another module with `export *`, which may export the new name too; rename by hand";
const DEFAULT_IMPORT: &str = "a default import of the defining module; it may be the function, and its calls can't be told apart";
const DYNAMIC: &str = "the defining module is loaded dynamically here; its uses can't be followed";
const OVERLOADS: &str = "the function has overload or ambient signatures; change it by hand";
const THIS_PARAM: &str = "a `this` parameter shifts argument positions; change it by hand";
const BARE_ARROW: &str = "an arrow function with a bare parameter; add parentheses around it first";
const STRING_NAME: &str = "an import or export by string name; rename it by hand";

/// JavaScript-family extensions a specifier or a path may end in.
const EXTS: &[&str] = &[".tsx", ".ts", ".mts", ".cts", ".jsx", ".js", ".mjs", ".cjs"];

pub(super) fn scan(
    lang: Language,
    path: &str,
    src: &str,
    target: &Target,
) -> Result<Option<Scan>, ScanError> {
    let parsed = crate::parse::parse_with_tree(lang, src).map_err(|_| ScanError::Parse)?;
    let root = parsed.tree.root_node();
    let mut cx = Cx {
        src,
        target,
        is_def: path == target.def_path,
        path,
        locals: Vec::new(),
        namespaces: Vec::new(),
        own: Vec::new(),
        names: Vec::new(),
        calls: Vec::new(),
        in_scope: false,
        reexports: false,
        other_star: None,
    };
    let mut params = None;
    if cx.is_def {
        let Some(p) = cx.definition(root)? else {
            // No longer defined here: nothing to rewrite (`plan` reports it).
            return Ok(None);
        };
        params = Some(p);
        cx.in_scope = true;
        cx.locals.push((target.name, true));
    }
    cx.imports(root)?;
    if !cx.in_scope {
        return Ok(None);
    }
    cx.uses(root)?;
    if let (true, Some(at), Some(_)) = (cx.reexports, cx.other_star, target.new_name) {
        return Err(ScanError::Unsupported(at, OTHER_STAR));
    }
    let Cx {
        mut names,
        mut calls,
        reexports,
        ..
    } = cx;
    names.sort_by_key(|r| (r.start, r.end));
    names.dedup();
    calls.sort_by_key(|l| l.inner.start);
    Ok(Some(Scan {
        names,
        params,
        calls,
        reexports,
    }))
}

struct Cx<'s> {
    src: &'s str,
    target: &'s Target<'s>,
    path: &'s str,
    is_def: bool,
    /// Local names bound to the target, and whether that name is the
    /// target's own (so its uses are renamed with it).
    locals: Vec<(&'s str, bool)>,
    /// Local names bound to the defining module (`import * as lib`,
    /// `const lib = require('./lib')`).
    namespaces: Vec<&'s str>,
    /// Start offsets of identifier tokens already accounted for (the
    /// definition's name, import specifiers).
    own: Vec<usize>,
    names: Vec<Range<usize>>,
    calls: Vec<List>,
    in_scope: bool,
    /// The file re-exports the target under its name (`export {foo} from`,
    /// `export * from`, `export {foo}` of an imported `foo`), so importers
    /// of this file are in scope too.
    reexports: bool,
    /// An `export * from` of some other module, at this offset: it may
    /// export the new name too.
    other_star: Option<usize>,
}

impl<'s> Cx<'s> {
    fn text(&self, n: Node) -> &'s str {
        self.src.get(n.byte_range()).unwrap_or("")
    }

    fn sig(&self) -> bool {
        self.target.signature
    }

    /// The single top-level definition's parameter list; `None` when there
    /// is none.
    fn definition(&mut self, root: Node) -> Result<Option<List>, ScanError> {
        let mut found: Vec<(Node, Node)> = Vec::new(); // (name, function node)
        let mut c = root.walk();
        for top in root.named_children(&mut c) {
            let decl = if top.kind() == "export_statement" {
                match top
                    .child_by_field_name("declaration")
                    .or_else(|| top.child_by_field_name("value"))
                {
                    Some(d) => d,
                    None => continue,
                }
            } else {
                top
            };
            self.definition_in(decl, &mut found)?;
        }
        match found.as_slice() {
            [] => Ok(None),
            [(name, func)] => {
                self.own.push(name.start_byte());
                self.names.push(name.byte_range());
                self.params_of(*func).map(Some)
            }
            _ => Err(ScanError::NoDefinition),
        }
    }

    fn definition_in<'t>(
        &self,
        decl: Node<'t>,
        found: &mut Vec<(Node<'t>, Node<'t>)>,
    ) -> Result<(), ScanError> {
        let named = |n: Node<'t>| -> Option<Node<'t>> {
            n.child_by_field_name("name")
                .filter(|id| id.kind() == "identifier" && self.text(*id) == self.target.name)
        };
        match decl.kind() {
            "function_declaration" | "generator_function_declaration" => {
                if let Some(id) = named(decl) {
                    found.push((id, decl));
                }
            }
            "function_signature" | "ambient_declaration" => {
                let sig = if decl.kind() == "ambient_declaration" {
                    let mut c = decl.walk();
                    let found = decl
                        .named_children(&mut c)
                        .find(|k| k.kind() == "function_signature");
                    found
                } else {
                    Some(decl)
                };
                if let Some(id) = sig.and_then(named) {
                    return Err(ScanError::Unsupported(id.start_byte(), OVERLOADS));
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut c = decl.walk();
                for d in decl.named_children(&mut c) {
                    if d.kind() != "variable_declarator" {
                        continue;
                    }
                    let (Some(id), Some(v)) = (named(d), d.child_by_field_name("value")) else {
                        continue;
                    };
                    if matches!(
                        v.kind(),
                        "arrow_function"
                            | "function_expression"
                            | "function"
                            | "generator_function"
                    ) {
                        found.push((id, v));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn params_of(&self, func: Node) -> Result<List, ScanError> {
        if let Some(p) = func.child_by_field_name("parameters") {
            let list = paren_list(p).ok_or(ScanError::Parse)?;
            let mut items = Vec::new();
            let mut c = p.walk();
            for it in p.named_children(&mut c) {
                if it.kind() == "comment" {
                    continue;
                }
                let (name, spread) = self.param_name(it);
                if self.sig() && name.as_deref() == Some("this") {
                    return Err(ScanError::Unsupported(it.start_byte(), THIS_PARAM));
                }
                items.push(ListItem {
                    range: it.byte_range(),
                    name,
                    spread,
                });
            }
            return Ok(List { inner: list, items });
        }
        // `x => ..`: no parentheses to rewrite.
        let p = func
            .child_by_field_name("parameter")
            .ok_or(ScanError::Parse)?;
        if self.sig() {
            return Err(ScanError::Unsupported(p.start_byte(), BARE_ARROW));
        }
        Ok(List {
            inner: p.byte_range(),
            items: vec![ListItem {
                range: p.byte_range(),
                name: Some(self.text(p).to_string()),
                spread: false,
            }],
        })
    }

    /// The name a parameter binds, and whether it is a rest parameter.
    fn param_name(&self, p: Node) -> (Option<String>, bool) {
        let ident = |n: Node| match n.kind() {
            "identifier" | "this" => Some(self.text(n).to_string()),
            _ => None,
        };
        match p.kind() {
            "identifier" => (ident(p), false),
            "assignment_pattern" => (p.child_by_field_name("left").and_then(ident), false),
            "rest_pattern" => (p.named_child(0).and_then(ident), true),
            "required_parameter" | "optional_parameter" => match p.child_by_field_name("pattern") {
                Some(pat) if pat.kind() == "rest_pattern" => {
                    (pat.named_child(0).and_then(ident), true)
                }
                Some(pat) => (ident(pat), false),
                None => (None, false),
            },
            _ => (None, false),
        }
    }

    /// Does the string literal `s` name the defining module?
    fn names_def(&self, s: Node) -> bool {
        if s.kind() != "string" {
            return false;
        }
        let t = self.text(s);
        let Some(spec) = t.get(1..t.len().saturating_sub(1)) else {
            return false;
        };
        !spec.contains('\\') && {
            // A bare specifier may name a module through a tsconfig
            // path alias or `baseUrl`; resolve it once. `exact` is the one
            // module meant where `lib.ts` and `lib/index.ts` both exist.
            let project = self.target.project;
            let (aliased, exact) = if is_relative(spec) {
                (None, project.ecma_pick(dir_of(self.path), spec))
            } else {
                let aliased = project.ts_resolve(self.path, spec);
                let exact = aliased.as_deref().and_then(|f| project.ecma_pick("", f));
                (aliased, exact)
            };
            let names = |def: &str| match (&exact, &aliased) {
                (Some(key), _) => stem(def) == key,
                (None, Some(file)) => same_module(file, def),
                (None, None) => resolves(self.path, spec, def),
            };
            names(self.target.def_path) || self.target.via.iter().any(|v| names(v))
        }
    }

    /// Imports and re-exports of the defining module, and CommonJS
    /// `require`s of it.
    fn imports(&mut self, root: Node) -> Result<(), ScanError> {
        let mut c = root.walk();
        for top in root.named_children(&mut c) {
            match top.kind() {
                "import_statement" => self.import(top)?,
                "export_statement" => self.reexport(top)?,
                _ => {}
            }
        }
        let mut err = None;
        walk(root, |n| {
            if err.is_none() && n.kind() == "call_expression" {
                if let Err(e) = self.require(n) {
                    err = Some(e);
                }
            }
        });
        err.map_or(Ok(()), Err)
    }

    fn import(&mut self, stmt: Node) -> Result<(), ScanError> {
        let mut c = stmt.walk();
        if let Some(req) = stmt
            .named_children(&mut c)
            .find(|k| k.kind() == "import_require_clause")
        {
            // TypeScript `import lib = require('./lib')`.
            if req
                .child_by_field_name("source")
                .is_some_and(|s| self.names_def(s))
            {
                return Err(ScanError::Unsupported(stmt.start_byte(), DYNAMIC));
            }
            return Ok(());
        }
        if !stmt
            .child_by_field_name("source")
            .is_some_and(|s| self.names_def(s))
        {
            return Ok(());
        }
        self.in_scope = true;
        let mut c = stmt.walk();
        let Some(clause) = stmt
            .named_children(&mut c)
            .find(|k| k.kind() == "import_clause")
        else {
            return Ok(()); // `import './lib'`
        };
        let mut c = clause.walk();
        for part in clause.named_children(&mut c) {
            match part.kind() {
                "identifier" => {
                    if self.sig() {
                        return Err(ScanError::Unsupported(part.start_byte(), DEFAULT_IMPORT));
                    }
                }
                "namespace_import" => {
                    if let Some(id) = part.named_child(0).filter(|i| i.kind() == "identifier") {
                        self.own.push(id.start_byte());
                        self.namespaces.push(self.text(id));
                    }
                }
                "named_imports" => {
                    let mut c = part.walk();
                    for spec in part.named_children(&mut c) {
                        if spec.kind() != "import_specifier" {
                            continue;
                        }
                        let Some(name) = spec.child_by_field_name("name") else {
                            continue;
                        };
                        if name.kind() == "string" {
                            if self.text(name).contains(self.target.name) {
                                return Err(ScanError::Unsupported(name.start_byte(), STRING_NAME));
                            }
                            continue;
                        }
                        if self.text(name) != self.target.name {
                            continue;
                        }
                        self.names.push(name.byte_range());
                        self.own.push(name.start_byte());
                        match spec.child_by_field_name("alias") {
                            Some(alias) => {
                                self.own.push(alias.start_byte());
                                self.locals.push((self.text(alias), false));
                            }
                            None => self.locals.push((self.target.name, true)),
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// `export {foo} from './lib'`, `export * from './lib'`.
    fn reexport(&mut self, stmt: Node) -> Result<(), ScanError> {
        let Some(source) = stmt.child_by_field_name("source") else {
            return Ok(());
        };
        let mut c = stmt.walk();
        let clause = stmt
            .named_children(&mut c)
            .find(|k| k.kind() == "export_clause");
        let mut c = stmt.walk();
        let namespace = stmt
            .named_children(&mut c)
            .any(|k| k.kind() == "namespace_export");
        if !self.names_def(source) {
            if clause.is_none() && !namespace && self.other_star.is_none() {
                self.other_star = Some(stmt.start_byte());
            }
            return Ok(());
        }
        self.in_scope = true;
        let Some(clause) = clause else {
            if namespace {
                // `export * as ns from`.
                return Err(ScanError::Unsupported(stmt.start_byte(), EXPORT_STAR));
            }
            // `export * from`: a barrel; nothing to rewrite here.
            self.reexports = true;
            return Ok(());
        };
        let mut c = clause.walk();
        for spec in clause.named_children(&mut c) {
            if spec.kind() != "export_specifier" {
                continue;
            }
            let Some(name) = spec.child_by_field_name("name") else {
                continue;
            };
            if name.kind() == "string" {
                if self.text(name).contains(self.target.name) {
                    return Err(ScanError::Unsupported(name.start_byte(), STRING_NAME));
                }
                continue;
            }
            if self.text(name) != self.target.name {
                continue;
            }
            let aliased = spec.child_by_field_name("alias").is_some();
            if self.sig() && !self.is_def && aliased {
                return Err(ScanError::Unsupported(name.start_byte(), REEXPORT_SIG));
            }
            self.names.push(name.byte_range());
            self.own.push(name.start_byte());
            if !aliased {
                self.reexports = true;
            }
        }
        Ok(())
    }

    /// `require('./lib')` and `import('./lib')` calls.
    fn require(&mut self, call: Node) -> Result<(), ScanError> {
        let (Some(func), Some(args)) = (
            call.child_by_field_name("function"),
            call.child_by_field_name("arguments"),
        ) else {
            return Ok(());
        };
        let dynamic = func.kind() == "import";
        if !(dynamic || (func.kind() == "identifier" && self.text(func) == "require")) {
            return Ok(());
        }
        let mut c = args.walk();
        let first: Vec<Node> = args
            .named_children(&mut c)
            .filter(|a| a.kind() != "comment")
            .collect();
        if first.len() != 1 || !self.names_def(first[0]) {
            return Ok(());
        }
        self.in_scope = true;
        if dynamic {
            return Err(ScanError::Unsupported(call.start_byte(), DYNAMIC));
        }
        let Some(parent) = call.parent() else {
            return Err(ScanError::Unsupported(call.start_byte(), DYNAMIC));
        };
        match parent.kind() {
            "variable_declarator" if is_field(parent, "value", call) => {
                let Some(pat) = parent.child_by_field_name("name") else {
                    return Err(ScanError::Unsupported(call.start_byte(), DYNAMIC));
                };
                match pat.kind() {
                    "identifier" => {
                        self.own.push(pat.start_byte());
                        self.namespaces.push(self.text(pat));
                    }
                    "object_pattern" => self.require_pattern(pat)?,
                    _ => return Err(ScanError::Unsupported(pat.start_byte(), DYNAMIC)),
                }
            }
            "member_expression" if is_field(parent, "object", call) => {
                self.member(parent)?;
            }
            _ => return Err(ScanError::Unsupported(call.start_byte(), DYNAMIC)),
        }
        Ok(())
    }

    /// `const {foo, foo: f, ...rest} = require('./lib')`.
    fn require_pattern(&mut self, pat: Node) -> Result<(), ScanError> {
        let mut c = pat.walk();
        for p in pat.named_children(&mut c) {
            match p.kind() {
                "shorthand_property_identifier_pattern" => {
                    if self.text(p) == self.target.name {
                        self.names.push(p.byte_range());
                        self.own.push(p.start_byte());
                        self.locals.push((self.target.name, true));
                    }
                }
                "pair_pattern" => {
                    let (Some(k), Some(v)) =
                        (p.child_by_field_name("key"), p.child_by_field_name("value"))
                    else {
                        continue;
                    };
                    if self.text(k) != self.target.name {
                        continue;
                    }
                    if k.kind() != "property_identifier" || v.kind() != "identifier" {
                        return Err(ScanError::Unsupported(p.start_byte(), DYNAMIC));
                    }
                    self.names.push(k.byte_range());
                    self.own.push(v.start_byte());
                    self.locals.push((self.text(v), false));
                }
                "comment" => {}
                // `...rest`, `foo = dflt`: the function may hide in them.
                _ => return Err(ScanError::Unsupported(p.start_byte(), DYNAMIC)),
            }
        }
        Ok(())
    }

    /// `<module>.<prop>` where `<module>` denotes the defining module.
    fn member(&mut self, m: Node) -> Result<(), ScanError> {
        let Some(prop) = m.child_by_field_name("property") else {
            return Err(ScanError::Unsupported(m.start_byte(), NS_VALUE_USE));
        };
        if prop.kind() != "property_identifier" {
            return Err(ScanError::Unsupported(prop.start_byte(), NS_VALUE_USE));
        }
        if self.text(prop) != self.target.name {
            return Ok(());
        }
        self.names.push(prop.byte_range());
        self.callee(m, true)
    }

    /// `n` denotes the target: record the call it is the callee of, or
    /// refuse a value use when the signature changes.
    fn callee(&mut self, n: Node, allowed_value: bool) -> Result<(), ScanError> {
        let Some(p) = n.parent() else { return Ok(()) };
        if p.kind() == "call_expression" && is_field(p, "function", n) {
            if let Some(args) = p
                .child_by_field_name("arguments")
                .filter(|a| a.kind() == "arguments")
            {
                self.calls.push(arg_list(args).ok_or(ScanError::Parse)?);
                return Ok(());
            }
        }
        if self.sig() && !(allowed_value && p.kind() == "type_query") && !self.allowed_export(n, p)
        {
            return Err(ScanError::Unsupported(n.start_byte(), VALUE_USE));
        }
        Ok(())
    }

    /// A use that exports the target from the defining file: `export
    /// default foo`, `module.exports = foo`, `exports.foo = foo`,
    /// `module.exports = {foo: foo}`.
    fn allowed_export(&self, n: Node, p: Node) -> bool {
        if !self.is_def || n.kind() != "identifier" {
            return false;
        }
        match p.kind() {
            "export_statement" => true,
            "assignment_expression" if is_field(p, "right", n) => p
                .child_by_field_name("left")
                .is_some_and(|l| self.is_exports(l) || self.is_exports_member(l, true)),
            "pair" if is_field(p, "value", n) => {
                p.child_by_field_name("key")
                    .is_some_and(|k| self.text(k) == self.target.name)
                    && p.parent().is_some_and(|o| self.is_exports_object(o))
            }
            _ => false,
        }
    }

    /// `module.exports`.
    fn is_exports(&self, n: Node) -> bool {
        n.kind() == "member_expression"
            && n.child_by_field_name("object")
                .is_some_and(|o| o.kind() == "identifier" && self.text(o) == "module")
            && n.child_by_field_name("property")
                .is_some_and(|p| self.text(p) == "exports")
    }

    /// `exports.foo` / `module.exports.foo` (any property when `any`).
    fn is_exports_member(&self, n: Node, any: bool) -> bool {
        n.kind() == "member_expression"
            && n.child_by_field_name("object").is_some_and(|o| {
                (o.kind() == "identifier" && self.text(o) == "exports") || self.is_exports(o)
            })
            && (any
                || n.child_by_field_name("property")
                    .is_some_and(|p| self.text(p) == self.target.name))
    }

    /// The object literal assigned to `module.exports`.
    fn is_exports_object(&self, o: Node) -> bool {
        o.kind() == "object"
            && o.parent().is_some_and(|a| {
                a.kind() == "assignment_expression"
                    && is_field(a, "right", o)
                    && a.child_by_field_name("left")
                        .is_some_and(|l| self.is_exports(l))
            })
    }

    /// Every other token of the file: references, shadowing bindings,
    /// collisions.
    fn uses(&mut self, root: Node) -> Result<(), ScanError> {
        let new_name = self
            .target
            .new_name
            .filter(|_| self.is_def || self.reexports || self.locals.iter().any(|l| l.1));
        let mut nodes = Vec::new();
        walk(root, |n| {
            if matches!(
                n.kind(),
                "identifier"
                    | "shorthand_property_identifier"
                    | "shorthand_property_identifier_pattern"
                    | "property_identifier"
            ) || is_class_name(n)
            {
                nodes.push(n);
            }
        });
        // The new name, re-exported from another module, at this offset.
        let mut exported: Option<usize> = None;
        for n in nodes {
            let t = self.text(n);
            if new_name == Some(t) && (n.kind() != "property_identifier" || self.export_key(n)) {
                match self.foreign(n) {
                    None => return Err(ScanError::Collision(n.start_byte())),
                    Some(Foreign::NotExported) => {}
                    Some(Foreign::Exported) => {
                        exported.get_or_insert(n.start_byte());
                    }
                }
                continue;
            }
            if self.own.contains(&n.start_byte()) {
                continue;
            }
            match n.kind() {
                "identifier" | "type_identifier" => {
                    if let Some(&(_, renamed)) = self.locals.iter().find(|l| l.0 == t) {
                        self.local(n, renamed)?;
                    } else if self.namespaces.contains(&t) {
                        self.namespace(n)?;
                    }
                }
                "shorthand_property_identifier" => {
                    if let Some(&(_, renamed)) = self.locals.iter().find(|l| l.0 == t) {
                        let exported = self.is_def
                            && renamed
                            && n.parent().is_some_and(|o| self.is_exports_object(o));
                        if !exported {
                            let why = if self.sig() { VALUE_USE } else { SHORTHAND };
                            return Err(ScanError::Unsupported(n.start_byte(), why));
                        }
                        self.names.push(n.byte_range());
                    } else if self.namespaces.contains(&t) {
                        return Err(ScanError::Unsupported(n.start_byte(), NS_VALUE_USE));
                    }
                }
                "shorthand_property_identifier_pattern" => {
                    if self.locals.iter().any(|l| l.0 == t) || self.namespaces.contains(&t) {
                        return Err(ScanError::Shadowed(n.start_byte()));
                    }
                }
                _ => {
                    // `exports.foo = ..`, `module.exports = {foo: ..}`.
                    if self.is_def && t == self.target.name && self.export_key(n) {
                        self.names.push(n.byte_range());
                    }
                }
            }
        }
        // Only now is `reexports` final: `local` sets it at an `export {foo}`
        // that may follow the foreign re-export.
        match exported {
            Some(at) if self.is_def || self.reexports => Err(ScanError::Collision(at)),
            _ => Ok(()),
        }
    }

    /// `n`, spelled like the new name, when it names an export of another
    /// module and binds nothing here; `None` when it may be a collision.
    fn foreign(&self, n: Node) -> Option<Foreign> {
        let spec = n.parent()?;
        let import = match spec.kind() {
            "import_specifier" => true,
            "export_specifier" => false,
            _ => return None,
        };
        let mut stmt = spec.parent()?;
        while !matches!(stmt.kind(), "import_statement" | "export_statement") {
            stmt = stmt.parent()?;
        }
        // Without a source, `export {y as x}` exports a local.
        let source = stmt.child_by_field_name("source")?;
        if self.names_def(source) {
            return None;
        }
        let is_name = is_field(spec, "name", n);
        match spec.child_by_field_name("alias") {
            Some(alias) if alias.kind() == "string" => None,
            Some(_) if is_name => Some(Foreign::NotExported),
            _ if import => None,
            _ => Some(Foreign::Exported),
        }
    }

    /// A property token naming a CommonJS export of the defining file.
    fn export_key(&self, n: Node) -> bool {
        if !self.is_def {
            return false;
        }
        let Some(p) = n.parent() else { return false };
        match p.kind() {
            "member_expression" => is_field(p, "property", n) && self.is_exports_member(p, true),
            "pair" => {
                is_field(p, "key", n) && p.parent().is_some_and(|o| self.is_exports_object(o))
            }
            _ => false,
        }
    }

    /// An identifier spelled like a local bound to the target.
    fn local(&mut self, n: Node, renamed: bool) -> Result<(), ScanError> {
        let Some(p) = n.parent() else { return Ok(()) };
        match binding(n, p) {
            Role::Binding => return Err(ScanError::Shadowed(n.start_byte())),
            Role::Ignore => return Ok(()),
            Role::JsxTag => {
                if self.text(n).starts_with(|c: char| c.is_ascii_lowercase()) {
                    return Ok(()); // An intrinsic element (`<div>`).
                }
            }
            Role::LocalExport => {
                if renamed {
                    self.names.push(n.byte_range());
                }
                // `export {foo}` of an imported `foo`: a re-export under its
                // name; `export {foo as x}` or `export {f}` of an alias
                // exports it under another name.
                let same_name = renamed && p.child_by_field_name("alias").is_none();
                if !self.is_def && same_name {
                    self.reexports = true;
                }
                if self.sig() && !self.is_def && !same_name {
                    return Err(ScanError::Unsupported(n.start_byte(), REEXPORT_SIG));
                }
                return Ok(());
            }
            Role::Reference => {}
        }
        if renamed {
            self.names.push(n.byte_range());
        }
        self.callee(n, true)
    }

    /// An identifier spelled like a namespace of the defining module.
    fn namespace(&mut self, n: Node) -> Result<(), ScanError> {
        let Some(p) = n.parent() else { return Ok(()) };
        match binding(n, p) {
            Role::Binding => return Err(ScanError::Shadowed(n.start_byte())),
            Role::Ignore => return Ok(()),
            _ => {}
        }
        match p.kind() {
            "member_expression" if is_field(p, "object", n) => self.member(p),
            // `lib.SomeType` in a type.
            "nested_type_identifier" => Ok(()),
            _ => Err(ScanError::Unsupported(n.start_byte(), NS_VALUE_USE)),
        }
    }
}

/// A name of another module's export, in `import {..} from` or
/// `export {..} from` (see `Cx::foreign`).
enum Foreign {
    /// `import {x as y} from`, `export {x as y} from`: `x` is not a name of
    /// this file at all.
    NotExported,
    /// `export {x} from`, `export {y as x} from`: this file exports `x`.
    Exported,
}

/// What an identifier token is, syntactically.
enum Role {
    /// It binds the name (a declaration, parameter, import...).
    Binding,
    /// A reference to whatever the name is bound to.
    Reference,
    /// The local name in `export {foo}` (no `from`).
    LocalExport,
    /// A JSX tag name: a reference unless lower-case.
    JsxTag,
    /// Neither (an imported or exported name that is not local).
    Ignore,
}

fn binding(n: Node, p: Node) -> Role {
    let field = |f: &str| is_field(p, f, n);
    let bind = |b: bool| if b { Role::Binding } else { Role::Reference };
    match p.kind() {
        "function_declaration"
        | "generator_function_declaration"
        | "function_expression"
        | "function"
        | "generator_function"
        | "function_signature"
        | "class_declaration"
        | "abstract_class_declaration"
        | "class"
        | "enum_declaration"
        | "internal_module"
        | "module"
        | "import_alias"
        | "variable_declarator" => bind(field("name")),
        "required_parameter" | "optional_parameter" => bind(field("pattern")),
        "assignment_pattern" | "object_assignment_pattern" | "for_in_statement" => {
            bind(field("left"))
        }
        "pair_pattern" => bind(field("value")),
        "catch_clause" => bind(field("parameter")),
        "arrow_function" => bind(field("parameter")),
        "formal_parameters" | "rest_pattern" | "array_pattern" | "object_pattern" => Role::Binding,
        "namespace_import" | "import_clause" | "import_require_clause" | "namespace_export" => {
            Role::Binding
        }
        "import_specifier" => {
            if field("name") && p.child_by_field_name("alias").is_some() {
                Role::Ignore
            } else {
                Role::Binding
            }
        }
        "export_specifier" => {
            let from = p
                .parent()
                .and_then(|c| c.parent())
                .is_some_and(|s| s.child_by_field_name("source").is_some());
            if field("alias") || from {
                Role::Ignore
            } else {
                Role::LocalExport
            }
        }
        "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
            if field("name") =>
        {
            Role::JsxTag
        }
        _ => Role::Reference,
    }
}

/// The name a TypeScript class binds. The grammar gives it the kind
/// `type_identifier`, but unlike the other names of that kind (interfaces,
/// type aliases, type parameters) it is also a value.
fn is_class_name(n: Node) -> bool {
    n.kind() == "type_identifier"
        && n.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                "class_declaration" | "abstract_class_declaration" | "class"
            ) && is_field(p, "name", n)
        })
}

fn is_field(parent: Node, field: &str, child: Node) -> bool {
    parent.child_by_field_name(field) == Some(child)
}

/// The bytes between a list node's parentheses.
fn paren_list(n: Node) -> Option<Range<usize>> {
    let (first, last) = (
        n.child(0)?,
        n.child(n.child_count().checked_sub(1)? as u32)?,
    );
    (first.kind() == "(" && last.kind() == ")").then(|| first.end_byte()..last.start_byte())
}

fn arg_list(args: Node) -> Option<List> {
    let inner = paren_list(args)?;
    let mut c = args.walk();
    let items = args
        .named_children(&mut c)
        .filter(|a| a.kind() != "comment")
        .map(|a| ListItem {
            range: a.byte_range(),
            name: None,
            spread: a.kind() == "spread_element",
        })
        .collect();
    Some(List { inner, items })
}

/// Pre-order walk of every node under `root`.
fn walk<'t>(root: Node<'t>, mut visit: impl FnMut(Node<'t>)) {
    let mut cursor = root.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        loop {
            if !cursor.goto_parent() {
                return;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// `path` has a JavaScript-family extension.
pub(super) fn is_ecma_path(path: &str) -> bool {
    EXTS.iter().any(|e| path.ends_with(e))
}

/// `path` without a JavaScript-family extension.
pub(super) fn stem(path: &str) -> &str {
    EXTS.iter()
        .find_map(|e| path.strip_suffix(e))
        .unwrap_or(path)
}

/// Does the relative specifier `spec`, written in `importer`, name
/// `def_path`? Extensions are optional and interchangeable within the family
/// (`./lib.js` names `lib.ts`), and a directory names its `index` file.
/// Bare specifiers (packages, path aliases) never do; path aliases are
/// resolved by the caller through the project's tsconfig.
fn resolves(importer: &str, spec: &str, def_path: &str) -> bool {
    if !is_relative(spec) {
        return false;
    }
    join(dir_of(importer), spec).is_some_and(|joined| same_module(&joined, def_path))
}

fn is_relative(spec: &str) -> bool {
    spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../")
}

/// The repository path `file` (extension optional, or a directory) names
/// the module `def_path`.
fn same_module(file: &str, def_path: &str) -> bool {
    let def = stem(def_path);
    let s = stem(file);
    s == def
        || def.strip_suffix("/index").is_some_and(|d| d == s)
        || (s.is_empty() && def == "index")
}

#[cfg(test)]
#[path = "ecma_tests.rs"]
mod tests;
