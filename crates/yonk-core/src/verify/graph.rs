//! The dependency graph between `(file, symbol)` nodes, and the backwards
//! walk that finds the files reaching a change.

use super::scan::{
    top_symbol, DeferredKey, ForwardEntry, Import, ImportedCalls, ANY_MEMBER, MODULE, NAMES,
};
use super::{support, unparsed, FileRec, Repo};
use crate::Language;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Re-export chains longer than this are cut off (and widen to whole files).
const MAX_DEPTH: usize = 32;

/// At most this many test files reached only through split-out members'
/// mentions are checked one by one (see [`Graph::reaching`]); past it,
/// all are kept.
const MAX_CHECKED: usize = 256;

/// What one file's imports bind, resolved to file ids.
#[derive(Default)]
struct Links {
    /// `local` -> `(file, exported name)` it is bound to.
    entities: HashMap<String, Vec<(u32, String)>>,
    /// `local` -> files of the module bound as a namespace.
    namespaces: HashMap<String, Vec<u32>>,
    /// Modules whose exports are visible unqualified.
    stars: Vec<u32>,
    /// Exported name -> `(file, name)` it re-exports.
    reexports: HashMap<String, Vec<(u32, String)>>,
    reexport_all: Vec<u32>,
    /// Re-export names/sources that did not resolve to an indexed file, plus
    /// TypeScript-only exports that bind no runtime value. They matter only to
    /// deferred literal keys, which must not narrow on a partial export walk;
    /// ordinary references keep their existing behavior.
    unresolved_reexports: Vec<String>,
    unresolved_reexport_all: bool,
    /// Exported name -> local names it stands for.
    aliases: HashMap<String, Vec<String>>,
    /// Files whose top-level names are visible without import.
    peers: Vec<u32>,
    /// Files loaded (top-level code run) when this one is.
    loads: Vec<u32>,
    /// Modules used opaquely: the whole file depends on all of them, and on
    /// what they re-export (see [`Resolver::open`]).
    opaque: Vec<u32>,
    /// Symbols the whole file depends on: `(file, symbol)` (a Rust glob
    /// import of an inline module, `use a::inner::*`).
    items: Vec<(u32, String)>,
    /// Modules this file loads only to re-export names from (see
    /// [`LangSupport::reexport_attr`](super::LangSupport::reexport_attr)):
    /// not dependencies of the files loading it, but part of its closure.
    lazy: Vec<u32>,
    /// Of an unscanned file's [`loads`](Self::loads), those not guessed.
    sure: Vec<u32>,
}

pub(crate) struct Graph {
    /// File of each node.
    node_file: Vec<u32>,
    /// Per file: its `<module>` node.
    module: Vec<u32>,
    /// Per file: symbol name -> node.
    symbols: Vec<HashMap<String, u32>>,
    /// Reverse edges: for each node, the nodes that depend on it.
    rev: Vec<Vec<u32>>,
    /// Forward edges: for each node, the nodes it depends on.
    fwd: Vec<Vec<u32>>,
    /// Per file: the modules it loads only to re-export from.
    lazy: Vec<Vec<u32>>,
    /// Per file: a node with no code of its own that everything using the
    /// file as a whole depends on ([`Graph::whole`]): opaque imports, star
    /// imports of a re-exporting package, a namespace used with no
    /// recognizable member. A deleted name seeds it (see [`Graph::names`]).
    /// That of a Python `__init__.py` depends on what the file imports,
    /// which such a use may reach too (see [`Resolver::imported`]).
    names: Vec<u32>,
    /// Conditional edges to split-out class members (Python
    /// `Class.method`, see `python_classes.rs`): a node mentioning a
    /// member's name depends on it only where the test running it also
    /// reaches the member's class (see [`Graph::reaching`]).
    members: MemberIndex,
    /// The nodes whose dependencies are guesses, each with those that are
    /// not: an unscanned file's (`unparsed.rs`), and the net under unknown
    /// imports, which is built from what tests reach, guesses included, and
    /// adds nothing to what they reach without it.
    guessed: HashMap<u32, Vec<u32>>,
}

impl Graph {
    pub(crate) fn build(files: &[FileRec], repo: &Repo) -> Graph {
        let index: HashMap<&str, u32> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.as_str(), i as u32))
            .collect();

        let mut node_file = Vec::new();
        let mut module = Vec::with_capacity(files.len());
        let mut symbols = Vec::with_capacity(files.len());
        let mut names = Vec::with_capacity(files.len());
        for (i, f) in files.iter().enumerate() {
            // Per file: `<module>`, `#names`, then the symbols by name,
            // which is the order their hops sort in (see `explain.rs`).
            module.push(node_file.len() as u32);
            node_file.push(i as u32);
            names.push(node_file.len() as u32);
            node_file.push(i as u32);
            let mut syms = HashMap::new();
            for s in f.scan.iter().flat_map(|s| &s.symbols) {
                syms.insert(s.name.clone(), node_file.len() as u32);
                node_file.push(i as u32);
            }
            symbols.push(syms);
        }

        let links: Vec<Links> = files.iter().map(|f| link(f, files, &index, repo)).collect();

        let mut graph = Graph {
            rev: vec![Vec::new(); node_file.len()],
            fwd: vec![Vec::new(); node_file.len()],
            members: MemberIndex::default(),
            node_file,
            module,
            symbols,
            lazy: links.iter().map(|l| l.lazy.clone()).collect(),
            names,
            guessed: HashMap::new(),
        };
        let mut edges: Vec<(u32, u32)> = Vec::new();
        let resolver = Resolver {
            graph: &graph,
            files,
            links: &links,
        };
        let members = Members::build(&resolver).index(&resolver, &mut edges);
        let mut names_index = None;
        for (i, f) in files.iter().enumerate() {
            let fi = i as u32;
            let m = graph.module[i];
            let l = &links[i];
            for &t in &l.loads {
                edges.push((m, graph.module[t as usize]));
            }
            let mut out = Vec::new();
            if is_package_init(f) {
                resolver.imported(fi, &mut out);
                let names = graph.names[i];
                edges.extend(out.drain(..).map(|t| (names, t)));
            }
            resolver.open(l.opaque.clone(), &mut out);
            // `from pkg import *` of a re-exporting package: any name may
            // come from any module it re-exports from.
            for &t in &l.stars {
                if !graph.lazy[t as usize].is_empty() {
                    graph.whole(t, &mut out);
                }
            }
            for (t, name) in &l.items {
                match graph.node(*t, name) {
                    Some(node) => out.push(node),
                    None => graph.whole(*t, &mut out),
                }
            }
            edges.extend(out.drain(..).map(|t| (m, t)));
            // An unscanned file: what its words name (see `unparsed.rs`).
            if let Some(guess) = &f.guess {
                let index = names_index.get_or_insert_with(|| unparsed::Index::new(files, repo));
                let found = index.matches(f, guess, &l.loads);
                for (t, name) in found.symbols {
                    edges.extend(graph.node(t, name).map(|node| (m, node)));
                }
                for t in found.files {
                    graph.whole(t, &mut out);
                    // What it re-exports by name (`from .dep import f`),
                    // apart: `imported` sorts all it is given.
                    let mut imported = Vec::new();
                    resolver.imported(t, &mut imported);
                    out.append(&mut imported);
                }
                out.sort_unstable();
                out.dedup();
                edges.extend(out.drain(..).map(|t| (m, t)));
            }
            let Some(scan) = &f.scan else {
                continue;
            };
            let mut via = Vec::new();
            resolver.refs(fi, &scan.module_refs, &scan.module_bare, &mut out, &mut via);
            edges.extend(out.drain(..).chain(via.drain(..)).map(|t| (m, t)));
            // Loading the module runs these symbols' decorators or
            // initializers (`@app.route(...)`, `JSON = register(...)`).
            for s in &scan.load_symbols {
                if let Some(&node) = graph.symbols[i].get(s) {
                    edges.push((m, node));
                }
            }
            for s in &scan.symbols {
                let Some(&node) = graph.symbols[i].get(&s.name) else {
                    continue;
                };
                edges.push((node, m));
                resolver.refs(fi, &s.refs, &s.bare, &mut out, &mut via);
                edges.extend(out.drain(..).chain(via.drain(..)).map(|t| (node, t)));
            }
        }
        for (from, to) in edges {
            if from != to {
                graph.rev[to as usize].push(from);
                graph.fwd[from as usize].push(to);
            }
        }
        for r in graph.rev.iter_mut().chain(&mut graph.fwd) {
            r.sort_unstable();
            r.dedup();
        }
        graph.members = members;
        for (i, f) in files.iter().enumerate() {
            if f.guess.is_some() {
                let sure = links[i].sure.iter().map(|&t| graph.module[t as usize]);
                let sure = sure.collect();
                graph.guessed.insert(graph.module[i], sure);
                graph.guessed.insert(graph.names[i], Vec::new());
            } else if f.net {
                for n in graph.file_nodes(i as u32) {
                    graph.guessed.insert(n, Vec::new());
                }
            }
        }
        graph
    }

    /// Whether node `from` depends on node `to` only by a guess.
    fn is_guess(&self, from: u32, to: u32) -> bool {
        self.guessed
            .get(&from)
            .is_some_and(|sure| !sure.contains(&to))
    }

    pub(crate) fn module(&self, file: u32) -> u32 {
        self.module[file as usize]
    }

    /// The node that the users of `file` as a whole depend on, and nothing
    /// else does: a change to it reaches the code that may reach any name of
    /// `file` without spelling it. It has no dependencies, except in a
    /// Python `__init__.py`: there it depends on everything imported.
    pub(crate) fn names(&self, file: u32) -> u32 {
        self.names[file as usize]
    }

    pub(crate) fn node(&self, file: u32, symbol: &str) -> Option<u32> {
        if symbol == MODULE {
            return Some(self.module(file));
        }
        self.symbols[file as usize].get(symbol).copied()
    }

    /// The file and symbol name (`<module>` for top-level code, `#names`
    /// for [`Graph::names`]) of `node`.
    pub(crate) fn describe(&self, node: u32) -> (u32, &str) {
        let file = self.node_file[node as usize];
        if node == self.names(file) {
            return (file, NAMES);
        }
        let name = self.symbols[file as usize]
            .iter()
            .find(|(_, &n)| n == node)
            .map_or(MODULE, |(name, _)| name.as_str());
        (file, name)
    }

    /// Number of nodes.
    pub(crate) fn len(&self) -> usize {
        self.rev.len()
    }

    /// The file node `n` belongs to.
    pub(crate) fn file_of(&self, n: u32) -> u32 {
        self.node_file[n as usize]
    }

    /// The nodes that depend directly on node `n`, sorted by id, not
    /// counting the nodes that mention it if it is a split-out member.
    pub(crate) fn dependents(&self, n: u32) -> &[u32] {
        &self.rev[n as usize]
    }

    /// Whether the graph has split-out class members.
    pub(crate) fn has_mentions(&self) -> bool {
        !self.members.member.is_empty()
    }

    /// For split-out member `n`: its class, and the nodes mentioning it
    /// (by name, and by a computed lookup), each sorted by id. They depend
    /// on `n` where whatever runs them also reaches that class.
    pub(crate) fn mentioned_by(&self, n: u32) -> Option<(u32, [&[u32]; 2])> {
        let &(class, name) = self.members.member.get(&n)?;
        Some((
            class,
            [&self.members.mentioners[name as usize], &self.members.any],
        ))
    }

    /// Every node of `file`, and of the modules it re-exports from.
    pub(crate) fn whole(&self, file: u32, out: &mut Vec<u32>) {
        out.push(self.module(file));
        out.push(self.names(file));
        out.extend(self.symbols[file as usize].values().copied());
        if self.lazy[file as usize].is_empty() {
            return;
        }
        let mut seen: HashSet<u32> = HashSet::from([file]);
        let mut stack: Vec<u32> = Vec::new();
        for &t in &self.lazy[file as usize] {
            if seen.insert(t) {
                stack.push(t);
            }
        }
        while let Some(f) = stack.pop() {
            out.push(self.module(f));
            out.push(self.names(f));
            out.extend(self.symbols[f as usize].values().copied());
            for &t in &self.lazy[f as usize] {
                if seen.insert(t) {
                    stack.push(t);
                }
            }
        }
    }

    /// The files with a node that depends, transitively, on any of `seeds`
    /// (the seeds' own files included). A path through a split-out class
    /// member's mention (`obj.run()` reaching `Class.run`) counts only for
    /// a file that itself reaches the member's class: the code running
    /// `obj.run()` can only hold a `Class` if something it runs makes or
    /// names one. Files only such paths reach are kept when `check(file)`
    /// holds and [`Graph::closure`] confirms them (one walk of the file's
    /// own closure each, up to [`MAX_CHECKED`] files); the rest are dropped (callers pass `check`
    /// for the files they report, tests).
    pub(crate) fn reaching(&self, seeds: &[u32], check: impl Fn(u32) -> bool) -> HashSet<u32> {
        self.reach(seeds, check, true)
    }

    /// [`Graph::reaching`] on no path through a guessed edge.
    pub(crate) fn reaching_surely(
        &self,
        seeds: &[u32],
        check: impl Fn(u32) -> bool,
    ) -> HashSet<u32> {
        self.reach(seeds, check, false)
    }

    fn reach(&self, seeds: &[u32], check: impl Fn(u32) -> bool, guesses: bool) -> HashSet<u32> {
        // Plain paths only: exact.
        let plain = self.walk(seeds, false, guesses);
        let mut files: HashSet<u32> = HashSet::new();
        for (n, &reached) in plain.iter().enumerate() {
            if reached {
                files.insert(self.node_file[n]);
            }
        }
        if !self.has_mentions() {
            return files;
        }
        // Paths through mentions, whatever class they need: candidates,
        // each confirmed by its own (gated) closure.
        let all = self.walk(seeds, true, guesses);
        let mut gated: Vec<u32> = Vec::new();
        for (n, &reached) in all.iter().enumerate() {
            let file = self.node_file[n];
            if reached && !files.contains(&file) && check(file) {
                gated.push(file);
            }
        }
        gated.sort_unstable();
        gated.dedup();
        // Each check walks the file's whole closure: past a cap, keep them
        // all (more tests, never fewer).
        if gated.len() > MAX_CHECKED {
            files.extend(gated);
            return files;
        }
        let mut is_seed = vec![false; self.rev.len()];
        for &s in seeds {
            is_seed[s as usize] = true;
        }
        for file in gated {
            let seed = |n: u32| is_seed[n as usize];
            if self.closure_over(file, seed, guesses).1 {
                files.insert(file);
            }
        }
        files
    }

    /// The nodes depending, transitively, on any of `seeds`, through the
    /// nodes mentioning a split-out member too when `mentions` is set.
    fn walk(&self, seeds: &[u32], mentions: bool, guesses: bool) -> Vec<bool> {
        let mut seen = vec![false; self.rev.len()];
        let mut stack: Vec<u32> = Vec::new();
        for &s in seeds {
            if !seen[s as usize] {
                seen[s as usize] = true;
                stack.push(s);
            }
        }
        while let Some(n) = stack.pop() {
            let by = match self.mentioned_by(n) {
                Some((_, by)) if mentions => by,
                _ => [&[][..], &[][..]],
            };
            for &d in self.rev[n as usize].iter().chain(by[0]).chain(by[1]) {
                if !seen[d as usize] && (guesses || !self.is_guess(d, n)) {
                    seen[d as usize] = true;
                    stack.push(d);
                }
            }
        }
        seen
    }

    /// The unscanned files (`guessing`) with a guessed edge on a way from
    /// `seeds` to one of the `tests`; where a split-out member's mention
    /// hides the way, all with a guessed edge the seeds reach.
    pub(crate) fn guesses_between(
        &self,
        seeds: &[u32],
        tests: impl Fn(u32) -> bool,
        guessing: impl Fn(u32) -> bool,
    ) -> Vec<u32> {
        let reached = self.walk(seeds, true, true);
        let mut used = vec![false; self.rev.len()];
        let mut stack: Vec<u32> = (0..self.rev.len() as u32)
            .filter(|&n| tests(self.file_of(n)))
            .collect();
        while let Some(n) = stack.pop() {
            if !std::mem::replace(&mut used[n as usize], true) {
                stack.extend(self.fwd[n as usize].iter().filter(|&&d| !used[d as usize]));
            }
        }
        let (mut between, mut near) = (Vec::new(), Vec::new());
        for &n in self.guessed.keys() {
            let file = self.file_of(n);
            let guess = self.fwd[n as usize]
                .iter()
                .any(|&d| reached[d as usize] && self.is_guess(n, d));
            if guess && guessing(file) {
                near.push(file);
                if used[n as usize] {
                    between.push(file);
                }
            }
        }
        let mut out = if between.is_empty() { near } else { between };
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The nodes of `file`.
    fn file_nodes(&self, file: u32) -> std::ops::Range<u32> {
        let start = self.module(file);
        let end = self
            .module
            .get(file as usize + 1)
            .copied()
            .unwrap_or(self.rev.len() as u32);
        start..end
    }

    /// Everything the nodes of `file` depend on, transitively: plain
    /// edges, and a split-out member's mention once its class is reached.
    /// `seen[n]` for each node reached; stops early when `stop(n)`.
    pub(crate) fn closure(&self, file: u32, stop: impl Fn(u32) -> bool) -> (Vec<bool>, bool) {
        self.closure_over(file, stop, true)
    }

    fn closure_over(
        &self,
        file: u32,
        stop: impl Fn(u32) -> bool,
        guesses: bool,
    ) -> (Vec<bool>, bool) {
        let mut seen = vec![false; self.rev.len()];
        // Class node -> members mentioned before the class was reached.
        let mut pending: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut stack: Vec<u32> = Vec::new();
        for n in self.file_nodes(file) {
            seen[n as usize] = true;
            stack.push(n);
        }
        let idx = &self.members;
        let mut unlocked: Vec<u32> = Vec::new();
        let visit = |d: u32,
                     seen: &mut Vec<bool>,
                     stack: &mut Vec<u32>,
                     pending: &mut HashMap<u32, Vec<u32>>,
                     unlocked: &mut Vec<u32>| {
            if !seen[d as usize] {
                seen[d as usize] = true;
                stack.push(d);
                // A class reached now unlocks the members mentioned
                // before it.
                if let Some(members) = pending.remove(&d) {
                    unlocked.extend(members);
                }
            }
        };
        while let Some(n) = stack.pop() {
            if stop(n) {
                return (seen, true);
            }
            for &d in &self.fwd[n as usize] {
                if !guesses && self.is_guess(n, d) {
                    continue;
                }
                visit(d, &mut seen, &mut stack, &mut pending, &mut unlocked);
            }
            let named = idx
                .mentions
                .get(&n)
                .into_iter()
                .flatten()
                .flat_map(|&name| &idx.by_name[name as usize]);
            let any = if idx.any.binary_search(&n).is_ok() {
                &idx.all[..]
            } else {
                &[]
            };
            for &m in named.chain(any) {
                match idx.member.get(&m) {
                    Some(&(c, _)) if !seen[c as usize] => pending.entry(c).or_default().push(m),
                    _ => visit(m, &mut seen, &mut stack, &mut pending, &mut unlocked),
                }
            }
            while let Some(m) = unlocked.pop() {
                visit(m, &mut seen, &mut stack, &mut pending, &mut unlocked);
            }
        }
        (seen, false)
    }
}

/// Resolve one file's imports against the repo.
/// Most plugin modules followed from one file (see [`plugins`]). Past it
/// the rest are not peers of that file (their fixtures are not resolved by
/// name), but each plugin still loads the plugins it lists itself, so a
/// whole-file change to one still reaches the file.
pub(super) const MAX_PLUGINS: usize = 256;

/// The repo files the test runner loads by name for `f` (see
/// [`FileScan::plugins`](super::scan::FileScan::plugins)): the plugins `f`
/// itself lists, those its `peers` list (a test's `conftest.py` files), and
/// the plugins those plugins list in turn. Their top-level names (pytest
/// fixtures) are visible to `f` and loading `f` loads them, so they join
/// its peers. Never `f` itself.
fn plugins(
    f: &FileRec,
    peers: &[u32],
    files: &[FileRec],
    index: &HashMap<&str, u32>,
    repo: &Repo,
) -> Vec<u32> {
    let listed = |file: &FileRec| -> Vec<u32> {
        let (Some(lang), Some(scan)) = (support(file.lang), &file.scan) else {
            return Vec::new();
        };
        scan.plugins
            .iter()
            .flat_map(|spec| lang.resolve(spec, &file.path, repo))
            .filter_map(|p| index.get(p.as_str()).copied())
            .collect()
    };
    let mut stack = listed(f);
    for &p in peers {
        stack.extend(listed(&files[p as usize]));
    }
    if stack.is_empty() {
        return stack;
    }
    let me = index.get(f.path.as_str()).copied();
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    while let Some(t) = stack.pop() {
        if Some(t) == me || seen.len() >= MAX_PLUGINS || !seen.insert(t) {
            continue;
        }
        stack.extend(listed(&files[t as usize]));
    }
    seen.into_iter().collect()
}

fn link(f: &FileRec, files: &[FileRec], index: &HashMap<&str, u32>, repo: &Repo) -> Links {
    let mut l = Links::default();
    let Some(lang) = support(f.lang) else {
        return l;
    };
    let ids = |paths: Vec<String>| -> Vec<u32> {
        paths
            .iter()
            .filter_map(|p| index.get(p.as_str()).copied())
            .collect()
    };
    l.peers = ids(lang.peers(&f.path, repo));
    let plugins = plugins(f, &l.peers, files, index, repo);
    l.peers.extend(plugins);
    l.peers.sort_unstable();
    l.peers.dedup();
    if lang.peers_are_loaded() {
        l.loads.extend_from_slice(&l.peers);
    } else {
        // Visible-only peers are reached through the symbols this file
        // names. A peer that could not be scanned has no symbols to name,
        // so it stays a load: any change to it reaches this file.
        l.loads.extend(
            l.peers
                .iter()
                .filter(|&&p| files[p as usize].scan.is_none()),
        );
    }
    let Some(scan) = &f.scan else {
        l.sure = l.loads.clone();
        for spec in f.guess.iter().flat_map(|g| &g.specs) {
            let targets = ids(lang.resolve(spec, &f.path, repo));
            l.loads.extend_from_slice(&targets);
            // Go spells the name of what it uses from a package (`pkg.F`),
            // so its packages are matched name by name (see `build`).
            if f.lang != Language::Go {
                l.opaque.extend(targets);
            }
        }
        l.loads.sort_unstable();
        l.loads.dedup();
        l.opaque.sort_unstable();
        l.opaque.dedup();
        return l;
    };
    // Targets of re-exporting imports, kept apart from `loads` so another
    // import of the same module still makes it a load.
    let mut lazy = Vec::new();
    for imp in &scan.imports {
        match imp {
            Import::Named { local, spec, name } => {
                let sub = ids(lang.submodule(spec, name, &f.path, repo));
                let targets = ids(lang.resolve(spec, &f.path, repo));
                for &t in &targets {
                    let attr = if sub.is_empty() {
                        let target = &files[t as usize];
                        lang.reexport_attr(&f.path, scan, &target.path, target.scan.as_ref())
                    } else {
                        None
                    };
                    match attr {
                        Some(attr) => {
                            // `from .types import Kind` also binds `pkg.types`.
                            l.namespaces.entry(attr).or_default().push(t);
                            lazy.push(t);
                        }
                        None => l.loads.push(t),
                    }
                }
                if sub.is_empty() {
                    // `use a::inner::f` with `inner` inline in `a.rs`: `f`
                    // is part of the symbol `inner`.
                    let name = lang
                        .inner_item(spec, &f.path, repo)
                        .unwrap_or_else(|| name.clone());
                    let bound = l.entities.entry(local.clone()).or_default();
                    bound.extend(targets.iter().map(|&t| (t, name.clone())));
                } else {
                    l.loads.extend_from_slice(&sub);
                    l.namespaces.entry(local.clone()).or_default().extend(sub);
                }
            }
            Import::Namespace { local, spec } => {
                let targets = ids(lang.resolve(spec, &f.path, repo));
                if targets.is_empty() {
                    continue;
                }
                l.loads.extend_from_slice(&targets);
                let local = if local.is_empty() {
                    // Go: the package's declared name, else the last path element.
                    targets
                        .iter()
                        .find_map(|&t| files[t as usize].scan.as_ref()?.package.clone())
                        .unwrap_or_else(|| spec.rsplit('/').next().unwrap_or(spec).to_string())
                } else {
                    local.clone()
                };
                l.namespaces.entry(local).or_default().extend(targets);
            }
            Import::Star { spec } => {
                let targets = ids(lang.resolve(spec, &f.path, repo));
                l.loads.extend_from_slice(&targets);
                match lang.inner_item(spec, &f.path, repo) {
                    // A glob of an inline module: its names are not top-level
                    // symbols of the file, so depend on the module itself.
                    Some(item) => l.items.extend(targets.iter().map(|&t| (t, item.clone()))),
                    None => l.stars.extend(targets),
                }
            }
            Import::Opaque { spec } => {
                let targets = ids(lang.resolve(spec, &f.path, repo));
                l.loads.extend_from_slice(&targets);
                l.opaque.extend(targets);
            }
            Import::SideEffect { spec } => {
                l.loads.extend(ids(lang.resolve(spec, &f.path, repo)));
            }
            Import::ReExport {
                exported,
                spec,
                name,
            } => {
                let targets = ids(lang.resolve(spec, &f.path, repo));
                if targets.is_empty() {
                    l.unresolved_reexports.push(exported.clone());
                }
                l.loads.extend_from_slice(&targets);
                let bound = l.reexports.entry(exported.clone()).or_default();
                bound.extend(targets.iter().map(|&t| (t, name.clone())));
            }
            Import::ReExportAll { spec } => {
                let targets = ids(lang.resolve(spec, &f.path, repo));
                l.unresolved_reexport_all |=
                    targets.is_empty() || scan.type_reexport_all.binary_search(spec).is_ok();
                l.loads.extend_from_slice(&targets);
                l.reexport_all.extend(targets);
            }
            // Read by the resolver through `Repo`; binds nothing here.
            Import::ModPath { .. } => {}
            Import::Alias { exported, local } => {
                l.aliases
                    .entry(exported.clone())
                    .or_default()
                    .push(local.clone());
            }
        }
    }
    l.unresolved_reexports
        .extend(scan.type_reexports.iter().cloned());
    l.loads.sort_unstable();
    l.loads.dedup();
    l.unresolved_reexports.sort_unstable();
    l.unresolved_reexports.dedup();
    lazy.sort_unstable();
    lazy.dedup();
    lazy.retain(|t| l.loads.binary_search(t).is_err());
    l.lazy = lazy;
    l
}

/// Split-out class members and who mentions them (see [`Graph::members`]).
#[derive(Default)]
struct MemberIndex {
    /// Split member -> its class node and name id.
    member: HashMap<u32, (u32, u32)>,
    /// Every split member, sorted.
    all: Vec<u32>,
    /// Name id -> the split members of that name.
    by_name: Vec<Vec<u32>>,
    /// Name id -> the nodes mentioning it, sorted.
    mentioners: Vec<Vec<u32>>,
    /// Node -> the name ids it mentions.
    mentions: HashMap<u32, Vec<u32>>,
    /// Nodes that mention every member (a computed lookup, a Python file
    /// that could not be scanned), sorted.
    any: Vec<u32>,
}

/// Python class members split into symbols of their own (`Class.method`,
/// see `python_classes.rs`), and which classes may keep them split.
struct Members<'a> {
    /// `(file, class node, member name, member node)`.
    list: Vec<(u32, Option<u32>, &'a str, u32)>,
    /// Classes that may split: node -> file and bases.
    classes: BTreeMap<u32, (u32, &'a [String])>,
    /// Classes that keep their methods: file, bases, and whether they are
    /// local ([`ClassInfo::local`](super::scan::ClassInfo::local)).
    whole: Vec<(u32, &'a [String], bool)>,
    /// Class nodes whose methods stay split.
    split: BTreeSet<u32>,
    /// Class node -> the classes naming it as a base.
    subclasses: BTreeMap<u32, Vec<u32>>,
    /// Class node -> the classes it names as bases.
    bases: BTreeMap<u32, Vec<u32>>,
}

impl<'a> Members<'a> {
    fn build(r: &Resolver<'a>) -> Members<'a> {
        let mut m = Members {
            list: Vec::new(),
            classes: BTreeMap::new(),
            whole: Vec::new(),
            split: BTreeSet::new(),
            subclasses: BTreeMap::new(),
            bases: BTreeMap::new(),
        };
        for (i, f) in r.files.iter().enumerate() {
            let Some(scan) = f.scan.as_ref().filter(|_| splits_classes(f.lang)) else {
                continue;
            };
            let fi = i as u32;
            for c in &scan.classes {
                match r.graph.node(fi, &c.name).filter(|_| !c.whole) {
                    Some(node) => {
                        m.classes.insert(node, (fi, c.bases.as_slice()));
                    }
                    None => m.whole.push((fi, c.bases.as_slice(), c.local)),
                }
            }
            for s in &scan.symbols {
                let Some((class, member)) = s.name.split_once('.') else {
                    continue;
                };
                // A JS accessor `get x` is mentioned as `x`.
                let member = member.rsplit(' ').next().unwrap_or(member);
                if let Some(node) = r.graph.node(fi, &s.name) {
                    m.list.push((fi, r.graph.node(fi, class), member, node));
                }
            }
        }
        m.settle(r);
        m
    }

    /// Decide which classes stay split. A class whose bases don't all
    /// resolve to classes that may split keeps its methods (an outside
    /// base like `json.JSONEncoder` calls `default` by name), and a class
    /// that keeps its methods makes the in-repo classes it inherits from,
    /// and those inheriting from it, keep theirs (that caller may call a
    /// mixin's method too). So a family of classes splits together or
    /// not at all. A class defined in a function whose bases all resolve
    /// to classes that may split is the exception: it keeps its methods
    /// in the function, but leaves its bases' split.
    fn settle(&mut self, r: &Resolver) {
        // Each class's bases that resolve to classes here, and whether
        // they all do.
        let resolved: BTreeMap<u32, (Vec<u32>, bool)> = self
            .classes
            .iter()
            .map(|(&node, &(file, bases))| {
                let mut found = Vec::new();
                let mut all = true;
                for base in bases {
                    let classes = self.base_classes(r, file, base);
                    all &= !classes.is_empty();
                    found.extend(classes);
                }
                (node, (found, all))
            })
            .collect();
        let mut subclasses: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut keep: Vec<u32> = Vec::new();
        for (&node, (bases, all)) in &resolved {
            for &b in bases {
                subclasses.entry(b).or_default().push(node);
            }
            if *all {
                self.split.insert(node);
            } else {
                keep.push(node);
            }
        }
        for &(file, bases, local) in &self.whole {
            let found: Vec<Vec<u32>> = bases
                .iter()
                .map(|base| self.base_classes(r, file, base))
                .collect();
            // A class defined in a function (`class CustomContext(
            // click.Context)` in a test) whose bases all resolve to classes
            // that may split adds no caller of their methods: it is like a
            // subclass that splits (bead yonk-999a).
            if local && found.iter().all(|c| !c.is_empty()) {
                continue;
            }
            keep.extend(found.into_iter().flatten());
        }
        // Spread through the family, each class once.
        let mut done: BTreeSet<u32> = BTreeSet::new();
        while let Some(node) = keep.pop() {
            if !done.insert(node) {
                continue;
            }
            self.split.remove(&node);
            keep.extend(resolved.get(&node).into_iter().flat_map(|(b, _)| b));
            keep.extend(subclasses.get(&node).into_iter().flatten().copied());
        }
        self.subclasses = subclasses;
        self.bases = resolved
            .into_iter()
            .map(|(node, (bases, _))| (node, bases))
            .collect();
    }

    /// Split class `class`, its bases and its subclasses, at any distance:
    /// the classes whose members `this.name` in a method of `class` may
    /// call (bead yonk-j2rm).
    fn lineage(&self, class: u32) -> BTreeSet<u32> {
        let mut seen: BTreeSet<u32> = BTreeSet::from([class]);
        for links in [&self.bases, &self.subclasses] {
            let mut stack: Vec<u32> = links.get(&class).into_iter().flatten().copied().collect();
            while let Some(c) = stack.pop() {
                if seen.insert(c) {
                    stack.extend(links.get(&c).into_iter().flatten().copied());
                }
            }
        }
        seen
    }

    /// Call `f` with each member node of split class `class` and of its
    /// subclasses, at any distance: what `this[key()]` in a method of
    /// `class` may call.
    fn family(&self, class: u32, mut f: impl FnMut(u32)) {
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut stack = vec![class];
        while let Some(c) = stack.pop() {
            if !seen.insert(c) {
                continue;
            }
            stack.extend(self.subclasses.get(&c).into_iter().flatten().copied());
        }
        for &(_, owner, _, node) in &self.list {
            if owner.is_some_and(|o| seen.contains(&o)) {
                f(node);
            }
        }
    }

    /// The class nodes (of classes that may split) base `base` of a class
    /// in `file` resolves to; empty if it resolves to anything else.
    fn base_classes(&self, r: &Resolver, file: u32, base: &str) -> Vec<u32> {
        let dotted = base.contains('.');
        let mut ids: Vec<String> = base.split('.').map(str::to_string).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out = Vec::new();
        r.refs(file, &ids, &[], &mut out, &mut Vec::new());
        out.sort_unstable();
        out.dedup();
        // `json.JSONEncoder` is never this file's own `JSONEncoder`.
        if dotted {
            out.retain(|&n| r.graph.file_of(n) != file);
        }
        let mut classes = Vec::new();
        for n in out {
            if self.classes.contains_key(&n) {
                classes.push(n);
            } else if r.graph.describe(n).1 != "__getattr__" {
                // Outside the repo, a module, or not a class that splits.
                return Vec::new();
            }
        }
        classes
    }

    /// Add the member edges: each member depends on its class, and a class
    /// that keeps its methods depends on them, as if they were part of it.
    /// Returns who mentions the split members (see [`Graph::reaching`]).
    fn index(&self, r: &Resolver, edges: &mut Vec<(u32, u32)>) -> MemberIndex {
        let mut idx = MemberIndex::default();
        let mut ids: HashMap<&str, u32> = HashMap::new();
        for &(file, class, name, node) in &self.list {
            let Some(class) = class else {
                // No class node to hang it on: part of the module.
                edges.push((r.graph.module(file), node));
                continue;
            };
            edges.push((node, class));
            if self.split.contains(&class) {
                let next = ids.len() as u32;
                let id = *ids.entry(name).or_insert(next);
                if id as usize == idx.by_name.len() {
                    idx.by_name.push(Vec::new());
                }
                idx.by_name[id as usize].push(node);
                idx.member.insert(node, (class, id));
                idx.all.push(node);
            } else {
                edges.push((class, node));
            }
        }
        if idx.member.is_empty() {
            return idx;
        }
        idx.all.sort_unstable();
        idx.mentioners = vec![Vec::new(); idx.by_name.len()];
        let mut mention = |idx: &mut MemberIndex, file: u32, from: u32, names: &[String]| {
            for n in names {
                if n == ANY_MEMBER {
                    idx.any.push(from);
                } else if let Some(class) = n.strip_prefix(ANY_MEMBER) {
                    // `this[key()]` in a method of `class`: it depends on
                    // every member of the class and of its subclasses.
                    match r.graph.node(file, class) {
                        Some(c) if self.split.contains(&c) => {
                            self.family(c, |m| edges.push((from, m)));
                        }
                        // Its members are part of it: nothing to mention.
                        Some(_) => {}
                        None => idx.any.push(from),
                    }
                } else if let Some(&id) = ids.get(n.as_str()) {
                    idx.mentions.entry(from).or_default().push(id);
                    idx.mentioners[id as usize].push(from);
                }
            }
        };
        // `this.name` edges (see `this_mentions`), added once `mention` is
        // done, and the split members by name and class.
        let mut this_edges: Vec<(u32, u32)> = Vec::new();
        let mut deferred_edges: Vec<(u32, u32)> = Vec::new();
        let mut by_member: HashMap<&str, Vec<(u32, u32)>> = HashMap::new();
        for &(_, class, name, node) in &self.list {
            if let Some(c) = class.filter(|c| self.split.contains(c)) {
                by_member.entry(name).or_default().push((c, node));
            }
        }
        for (i, f) in r.files.iter().enumerate() {
            if !splits_classes(f.lang) {
                continue;
            }
            let fi = i as u32;
            let module = r.graph.module(fi);
            let Some(scan) = &f.scan else {
                // Can't tell what it calls: anything.
                idx.any.push(module);
                continue;
            };
            mention(&mut idx, fi, module, &scan.module_refs);
            mention(&mut idx, fi, module, &scan.module_strs);
            for s in &scan.symbols {
                if let Some(node) = r.graph.node(fi, &s.name) {
                    if s.this_refs.is_empty() {
                        mention(&mut idx, fi, node, &s.refs);
                    } else {
                        let named = self.this_mentions(
                            r,
                            fi,
                            node,
                            &s.name,
                            &s.this_refs,
                            &s.field_refs,
                            &by_member,
                            &mut this_edges,
                        );
                        let refs: Vec<String> = s
                            .refs
                            .iter()
                            .filter(|n| named.binary_search(&n.as_str()).is_err())
                            .cloned()
                            .collect();
                        mention(&mut idx, fi, node, &refs);
                    }
                    mention(&mut idx, fi, node, &s.strs);
                }
            }
            for key in &scan.deferred_keys {
                let from = match key.symbol.as_str() {
                    MODULE => module,
                    name => r.graph.node(fi, name).unwrap_or(module),
                };
                if self.resolve_deferred(r, fi, from, key, &mut deferred_edges) {
                    continue;
                }
                // Resolution failed: widen this lookup, without touching a
                // wildcard another lookup in the same symbol already added.
                let fallback = key
                    .class
                    .as_ref()
                    .map_or_else(|| ANY_MEMBER.to_string(), |c| format!("{ANY_MEMBER}{c}"));
                mention(&mut idx, fi, from, std::slice::from_ref(&fallback));
            }
        }
        edges.extend(this_edges);
        edges.extend(deferred_edges);
        Self::forwarders(r, &mut idx);
        for v in idx.mentioners.iter_mut() {
            v.sort_unstable();
            v.dedup();
        }
        idx.any.sort_unstable();
        idx.any.dedup();
        idx
    }
}

impl Members<'_> {
    /// Resolve every callee of a deferred computed key through the importing
    /// file, following aliases and bounded re-export chains just as ordinary
    /// references do. Narrow only when all callees resolve to one distinct
    /// function node whose defining scan proves its literal returns. Keep the
    /// ordinary caller -> function edge; that function's string mentions then
    /// reach exactly the members its returned literals name.
    fn resolve_deferred(
        &self,
        r: &Resolver,
        file: u32,
        from: u32,
        key: &DeferredKey,
        edges: &mut Vec<(u32, u32)>,
    ) -> bool {
        let mut resolved = BTreeSet::new();
        for callee in &key.callees {
            let ids = [callee.clone()];
            let mut out = Vec::new();
            r.refs(file, &ids, &[], &mut out, &mut Vec::new());
            // `refs` deliberately widens ordinary dependencies without
            // saying whether it did. For this narrowing, rerun the bounded
            // export walk with its completeness bit and reject every partial
            // answer (including a cycle beside one successfully found name).
            let certain = r.links[file as usize]
                .entities
                .get(callee)
                .is_some_and(|bound| {
                    !bound.is_empty()
                        && bound.iter().all(|(target, exported)| {
                            let mut checked = Vec::new();
                            r.export_certain(*target, exported, &mut checked)
                        })
                });
            if out.is_empty() || !certain {
                return false;
            }
            resolved.extend(out);
        }
        let [node] = resolved.into_iter().collect::<Vec<_>>()[..] else {
            return false;
        };
        let (home, name) = r.graph.describe(node);
        let proven = r.files[home as usize].scan.as_ref().is_some_and(|scan| {
            scan.literal_functions
                .binary_search_by(|f| f.as_str().cmp(name))
                .is_ok()
        });
        if proven {
            edges.push((from, node));
        }
        proven
    }

    /// `this.name` in a method of class `C` (see
    /// [`Symbol::this_refs`](super::scan::Symbol::this_refs)): `from`
    /// depends on the members called `name` of `C`'s lineage (see
    /// [`Self::lineage`]) instead of every split member of that name.
    /// `by_member` maps a name to the split members of that name, with
    /// their classes. Returns the names so resolved, sorted; a name where
    /// any of its receiver classes does not resolve to one split class,
    /// either in this file or through its imports, or a `this.f.name` field
    /// ref whose enclosing class is not a leaf split class without bases or
    /// subclasses, is left to its plain mention.
    #[allow(clippy::too_many_arguments)]
    fn this_mentions<'s>(
        &self,
        r: &Resolver,
        file: u32,
        from: u32,
        sym_name: &str,
        this_refs: &'s [String],
        field_refs: &[String],
        by_member: &HashMap<&str, Vec<(u32, u32)>>,
        edges: &mut Vec<(u32, u32)>,
    ) -> Vec<&'s str> {
        let mut by_name: BTreeMap<&'s str, Vec<&'s str>> = BTreeMap::new();
        for entry in this_refs {
            if let Some((class, name)) = entry.split_once('.') {
                by_name.entry(name).or_default().push(class);
            }
        }
        let leaf_owner = (!field_refs.is_empty()).then(|| {
            r.graph
                .node(file, top_symbol(None, sym_name))
                .is_some_and(|owner| {
                    self.split.contains(&owner)
                        && self.bases.get(&owner).map_or(true, Vec::is_empty)
                        && self.subclasses.get(&owner).map_or(true, Vec::is_empty)
                })
        });
        let mut named = Vec::new();
        let mut lineages: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for (name, classes) in by_name {
            if field_refs
                .binary_search_by(|f| f.as_str().cmp(name))
                .is_ok()
                && leaf_owner != Some(true)
            {
                continue;
            }
            let mut resolved = Vec::with_capacity(classes.len());
            let mut ok = true;
            for class in classes {
                let c = match r.graph.node(file, class) {
                    Some(c) if self.split.contains(&c) => Some(c),
                    Some(_) => None,
                    None => {
                        // An imported local receiver names its class under the
                        // import's local name. Resolve aliases and barrels too,
                        // but narrow only an unambiguous split class: a function,
                        // whole class, opaque module or whole-file expansion
                        // keeps the plain mention.
                        let ids = [class.to_string()];
                        let mut out = Vec::new();
                        r.refs(file, &ids, &[], &mut out, &mut Vec::new());
                        out.sort_unstable();
                        out.dedup();
                        match out.as_slice() {
                            &[c] if self.split.contains(&c) => Some(c),
                            _ => None,
                        }
                    }
                };
                match c {
                    Some(c) => resolved.push(c),
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            named.push(name);
            let Some(members) = by_member.get(name) else {
                continue;
            };
            resolved.sort_unstable();
            resolved.dedup();
            for &c in &resolved {
                lineages.entry(c).or_insert_with(|| self.lineage(c));
            }
            for &(owner, m) in members {
                if m != from && resolved.iter().any(|c| lineages[c].contains(&owner)) {
                    edges.push((from, m));
                }
            }
        }
        named.sort_unstable();
        named.dedup();
        named
    }

    /// A lookup that forwards a parameter of a function (see
    /// [`FileScan::forwarders`](super::scan::FileScan::forwarders))
    /// mentions only the strings its callers pass, which its own file
    /// checked. Another file naming one of its entry functions may pass
    /// anything, unless it only calls the function, passing literals for
    /// the forwarded parameter, or a parameter of a chain of its own
    /// whose callers in other files do the same, and so on (see
    /// [`FileScan::imported_calls`](super::scan::FileScan::imported_calls)):
    /// otherwise the lookup mentions every member.
    fn forwarders(r: &Resolver, idx: &mut MemberIndex) {
        let mut wanted: HashMap<&str, Vec<u32>> = HashMap::new();
        let mut any = false;
        for (i, f) in r.files.iter().enumerate() {
            let Some(scan) = f.scan.as_ref().filter(|_| forwards(f.lang)) else {
                continue;
            };
            any |= !scan.forwarders.is_empty();
            let chains = scan.imported_calls.iter().flat_map(|c| &c.via);
            let entries = scan
                .forwarders
                .iter()
                .flat_map(|fw| &fw.entries)
                .chain(chains.flat_map(|v| &v.entries));
            for e in entries {
                wanted.entry(e.name.as_str()).or_default().push(i as u32);
            }
        }
        if !any {
            return;
        }
        for homes in wanted.values_mut() {
            homes.sort_unstable();
            homes.dedup();
        }
        // Entry names another Python file mentions: `(home, name)` -> each
        // such file and its calls, `None` when it may do anything with it.
        let mut named_elsewhere: Named = BTreeMap::new();
        for (i, f) in r.files.iter().enumerate() {
            let Some(scan) = f.scan.as_ref() else {
                continue;
            };
            if f.lang != Language::Python {
                // TypeScript / JavaScript (bead yonk-liyg): a variable key
                // is a mention unless some file passes a built name. Only
                // the calls that do count, matched by callee name; never
                // across languages.
                if !forwards(f.lang) {
                    continue;
                }
                for calls in &scan.imported_calls {
                    for &home in wanted.get(calls.name.as_str()).into_iter().flatten() {
                        let ecma = r.files[home as usize].lang != Language::Python;
                        if home != i as u32 && ecma {
                            named_elsewhere
                                .entry((home, calls.name.as_str()))
                                .or_default()
                                .push((i as u32, Some(calls)));
                        }
                    }
                }
                continue;
            }
            let lists = [&scan.module_refs, &scan.module_strs]
                .into_iter()
                .chain(scan.symbols.iter().flat_map(|s| [&s.refs, &s.strs]));
            // `from pkg.compat import f as g` names `f` only in the import.
            let imported = scan.imports.iter().filter_map(|imp| match imp {
                Import::Named { name, .. } | Import::ReExport { name, .. } => Some(name),
                _ => None,
            });
            let mut names: BTreeSet<&str> = BTreeSet::new();
            for name in lists.flatten().chain(imported) {
                if wanted.contains_key(name.as_str()) {
                    names.insert(name.as_str());
                }
            }
            for name in names {
                let calls = scan.imported_calls.iter().find(|c| c.name == name);
                for &home in &wanted[name] {
                    if home != i as u32 && r.files[home as usize].lang == Language::Python {
                        named_elsewhere
                            .entry((home, name))
                            .or_default()
                            .push((i as u32, calls));
                    }
                }
            }
        }
        for (i, f) in r.files.iter().enumerate() {
            let fi = i as u32;
            for fw in f.scan.iter().flat_map(|s| &s.forwarders) {
                if !Self::unknown_callers(fi, &fw.entries, &named_elsewhere) {
                    continue;
                }
                let node = match fw.symbol.as_str() {
                    MODULE => Some(r.graph.module(fi)),
                    o => r.graph.node(fi, o),
                };
                // No node of its own: part of the module.
                idx.any.push(node.unwrap_or_else(|| r.graph.module(fi)));
            }
        }
    }

    /// Whether some file other than its own may pass anything for the
    /// parameter of one of `entries` (of file `home`): following the
    /// chains other files pass it on through (see
    /// [`ImportedVia`](super::scan::ImportedVia)), across at most
    /// [`MAX_LINKS`] functions; a longer walk counts as unknown.
    fn unknown_callers(home: u32, entries: &[ForwardEntry], named: &Named) -> bool {
        let mut todo: Vec<(u32, &ForwardEntry)> = entries.iter().map(|e| (home, e)).collect();
        let mut seen: BTreeSet<(u32, &ForwardEntry)> = BTreeSet::new();
        while let Some((home, e)) = todo.pop() {
            if !seen.insert((home, e)) {
                continue;
            }
            if seen.len() > MAX_LINKS {
                return true;
            }
            for &(file, calls) in named.get(&(home, e.name.as_str())).into_iter().flatten() {
                let Some(chains) = calls.and_then(|c| c.passes(e)) else {
                    return true;
                };
                todo.extend(chains.into_iter().flatten().map(|link| (file, link)));
            }
        }
        false
    }
}

/// Most functions, over all files, a forwarded lookup's callers may pass
/// its name through (see [`Members::unknown_callers`]).
const MAX_LINKS: usize = 64;

/// Languages whose scans record forwarded lookups (see
/// [`Members::forwarders`]): Python (`python_classes.rs`), TypeScript and
/// JavaScript (`ecma_classes/forward.rs`).
fn forwards(lang: Language) -> bool {
    splits_classes(lang)
}

/// See [`Members::forwarders`].
type Named<'a> = BTreeMap<(u32, &'a str), Vec<(u32, Option<&'a ImportedCalls>)>>;

/// Languages whose classes may split their methods into symbols of their
/// own: Python (`python_classes.rs`), TypeScript and JavaScript
/// (`ecma_classes.rs`).
fn splits_classes(lang: Language) -> bool {
    matches!(
        lang,
        Language::Python | Language::TypeScript | Language::Tsx | Language::JavaScript
    )
}

/// Whether `f` is the `__init__` file of a Python package.
fn is_package_init(f: &FileRec) -> bool {
    let name = f.path.rsplit('/').next().unwrap_or(&f.path);
    f.lang == Language::Python && matches!(name, "__init__.py" | "__init__.pyi")
}

/// The state of one [`Resolver::export_in`] walk.
struct ExportWalk<'v> {
    seen: HashSet<(u32, String)>,
    /// Cleared by an opaque module, a missing target, a cycle or the depth
    /// cutoff: the nodes found may not be all.
    certain: bool,
    /// Modules the name stands for as a whole (a re-exported namespace, or
    /// where the depth cutoff hit). The walk pushes only their own nodes: the
    /// caller follows what they re-export with [`Resolver::open`].
    wide: Vec<u32>,
    /// See [`Resolver::pass`].
    via: &'v mut Vec<u32>,
}

impl<'v> ExportWalk<'v> {
    fn new(via: &'v mut Vec<u32>) -> Self {
        ExportWalk {
            seen: HashSet::new(),
            certain: true,
            wide: Vec::new(),
            via,
        }
    }
}

struct Resolver<'a> {
    graph: &'a Graph,
    files: &'a [FileRec],
    links: &'a [Links],
}

impl Resolver<'_> {
    /// The nodes the identifiers `ids` (sorted) of a symbol in `file` refer
    /// to. `bare` (sorted) are the imported names among them it uses other
    /// than through an attribute (see [`Symbol::bare`](super::scan::Symbol::bare)).
    /// The modules the names are re-exported through go to `via` (see
    /// [`Resolver::pass`]).
    fn refs(
        &self,
        file: u32,
        ids: &[String],
        bare: &[String],
        out: &mut Vec<u32>,
        via: &mut Vec<u32>,
    ) {
        let l = &self.links[file as usize];
        for n in ids {
            if let Some(node) = self.graph.node(file, n) {
                out.push(node);
            }
            for &p in &l.peers {
                if let Some(node) = self.graph.node(p, n) {
                    out.push(node);
                }
            }
            if let Some(bound) = l.entities.get(n) {
                for (t, name) in bound {
                    // `ns[key]`: tested first, as an unparseable module
                    // behind a barrel "exports" every name, this one too.
                    if name == ANY_MEMBER {
                        self.open(vec![*t], out);
                        continue;
                    }
                    self.pass(file, *t, name, via);
                    if !self.export(*t, name, out, via) {
                        self.graph.whole(*t, out);
                    }
                }
            }
            for &t in &l.stars {
                self.export(t, n, out, via);
            }
        }
        for (local, targets) in &l.namespaces {
            if ids.binary_search(local).is_err() {
                continue;
            }
            // `getattr(ns, name)`, `f(ns)`: any member, whatever else the
            // symbol names (a local `core` must not stand for `ns.core`).
            if bare.binary_search(local).is_ok() {
                self.open(targets.clone(), out);
                continue;
            }
            // `ns.member`: depend on the members named in this symbol. If
            // none is recognizable the namespace is used opaquely.
            let mut matched = false;
            for &t in targets {
                for x in ids {
                    if self.export(t, x, out, via) {
                        self.pass(file, t, x, via);
                        matched = true;
                    }
                }
                // A Python module `__getattr__` serves the names it doesn't
                // bind, which a member we couldn't match may be.
                if let Some(node) = self.graph.node(t, "__getattr__") {
                    out.push(node);
                }
            }
            if !matched {
                self.open(targets.clone(), out);
            }
        }
    }

    /// Record in `via` that a name `from` imports is found through module
    /// `t`: whoever uses the name runs `t`, but where `from` loads `t` only
    /// to re-export from it ([`Links::lazy`]) nothing else says so. A `t`
    /// that defines `name` itself needs no record: the symbol depends on it.
    fn pass(&self, from: u32, t: u32, name: &str, via: &mut Vec<u32>) {
        if self.graph.lazy[from as usize].binary_search(&t).is_ok()
            && self.files[t as usize].scan.is_some()
            && !self.graph.symbols[t as usize].contains_key(name)
        {
            via.push(self.graph.module(t));
        }
    }

    /// Push what the names that `file` imports stand for: code using `file`
    /// as a whole (`getattr(pkg, key)`) may reach any of them. `import *`
    /// passes on the names its module imports, so those are followed too.
    fn imported(&self, file: u32, out: &mut Vec<u32>) {
        let mut via = Vec::new();
        let mut seen = HashSet::from([file]);
        let mut stack = vec![file];
        while let Some(f) = stack.pop() {
            let l = &self.links[f as usize];
            for (t, name) in l.entities.values().flatten() {
                self.pass(f, *t, name, &mut via);
                if !self.export(*t, name, out, &mut via) {
                    self.graph.whole(*t, out);
                }
            }
            for &t in l.namespaces.values().flatten() {
                self.graph.whole(t, out);
            }
            for &t in &l.stars {
                self.graph.whole(t, out);
                if seen.insert(t) {
                    stack.push(t);
                }
            }
        }
        out.append(&mut via);
        out.sort_unstable();
        out.dedup();
    }

    /// Push the nodes that export `name` of `file` stands for, and to `via`
    /// the modules it is re-exported through ([`Resolver::pass`]). Returns
    /// whether `file` exports `name` at all.
    fn export(&self, file: u32, name: &str, out: &mut Vec<u32>, via: &mut Vec<u32>) -> bool {
        let mut walk = ExportWalk::new(via);
        let found = self.export_in(file, name, out, &mut walk, 0);
        let wide = walk.wide;
        if !wide.is_empty() {
            self.open(wide, out);
        }
        found
    }

    /// Push every node of the modules on `stack`, used as a whole
    /// (`await import('./index')`, `ns[key]`), and what they re-export, by
    /// name or with `export *`, through any number of barrels. Only
    /// TypeScript and JavaScript modules are followed; the others have
    /// [`Graph::whole`]. A named import that fails to resolve must not come
    /// here: it would depend on everything behind the barrel.
    ///
    /// Barrels may form cycles, so this loops over modules, each once, and
    /// calls neither itself nor [`Resolver::export`].
    fn open(&self, mut stack: Vec<u32>, out: &mut Vec<u32>) {
        let mut via = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        while let Some(f) = stack.pop() {
            if !seen.insert(f) {
                continue;
            }
            self.graph.whole(f, out);
            let file = &self.files[f as usize];
            let Some(scan) = file.scan.as_ref() else {
                continue;
            };
            if !super::ecma::supports(file.lang) {
                continue;
            }
            let l = &self.links[f as usize];
            for (t, name) in l.reexports.values().flatten() {
                let mut walk = ExportWalk::new(&mut via);
                if !self.export_in(*t, name, out, &mut walk, 0) {
                    self.graph.whole(*t, out);
                }
                stack.append(&mut walk.wide);
            }
            // `import { f } from './core'; export { f }`. Names the
            // file declares are in already.
            for name in l.aliases.keys() {
                let mut walk = ExportWalk::new(&mut via);
                self.export_in(f, name, out, &mut walk, 0);
                stack.append(&mut walk.wide);
            }
            stack.extend(&l.reexport_all);
            // `export * as ns from` scans like `import * as ns from`, but
            // nothing in the file mentions `ns`. A mentioned one has edges
            // of its own, and following it here would add all that a
            // CommonJS file requires.
            for (local, targets) in &l.namespaces {
                let mentioned = scan.module_refs.binary_search(local).is_ok()
                    || scan
                        .symbols
                        .iter()
                        .any(|s| s.refs.binary_search(local).is_ok());
                if !mentioned {
                    stack.extend(targets);
                }
            }
        }
        out.append(&mut via);
    }

    /// [`Resolver::export`], additionally reporting that no opaque module,
    /// missing target, cycle or depth cutoff made the result incomplete.
    fn export_certain(&self, file: u32, name: &str, out: &mut Vec<u32>) -> bool {
        let mut via = Vec::new();
        let mut walk = ExportWalk::new(&mut via);
        let found = self.export_in(file, name, out, &mut walk, 0);
        found && walk.certain
    }

    fn export_in(
        &self,
        file: u32,
        name: &str,
        out: &mut Vec<u32>,
        walk: &mut ExportWalk,
        depth: usize,
    ) -> bool {
        if self.files[file as usize].scan.is_none() {
            // Opaque file: any name may live there.
            out.push(self.graph.module(file));
            walk.certain = false;
            return true;
        }
        if let Some(&node) = self.graph.symbols[file as usize].get(name) {
            out.push(node);
            return true;
        }
        if depth > MAX_DEPTH {
            self.graph.whole(file, out);
            walk.wide.push(file);
            walk.certain = false;
            return true;
        }
        if !walk.seen.insert((file, name.to_string())) {
            walk.certain = false;
            return false;
        }
        let l = &self.links[file as usize];
        if l.unresolved_reexports
            .binary_search_by(|exported| exported.as_str().cmp(name))
            .is_ok()
        {
            walk.certain = false;
        }
        let mut found = false;
        for local in l.aliases.get(name).into_iter().flatten() {
            let here = self.export_in(file, local, out, walk, depth + 1);
            walk.certain &= here;
            found |= here;
        }
        for (t, n) in l.entities.get(name).into_iter().flatten() {
            // An import is a local binding, not by itself a value re-export.
            // Ordinary reference resolution follows it, but a deferred key
            // cannot let it suppress a barrel's actual star exports.
            walk.certain = false;
            self.pass(file, *t, n, walk.via);
            if !self.export_in(*t, n, out, walk, depth + 1) {
                self.graph.whole(*t, out);
                walk.certain = false;
            }
            found = true;
        }
        for &t in l.namespaces.get(name).into_iter().flatten() {
            self.graph.whole(t, out);
            walk.wide.push(t);
            walk.certain = false;
            found = true;
        }
        for (t, n) in l.reexports.get(name).into_iter().flatten() {
            self.pass(file, *t, n, walk.via);
            if !self.export_in(*t, n, out, walk, depth + 1) {
                self.graph.whole(*t, out);
                walk.certain = false;
            }
            found = true;
        }
        if !found {
            // Named exports shadow star exports. If no named source resolved,
            // an unresolved star may hold this name too, even when another
            // star already produced one candidate.
            walk.certain &= !l.unresolved_reexport_all;
            for &t in &l.reexport_all {
                found |= self.export_in(t, name, out, walk, depth + 1);
            }
        }
        if !found {
            for &t in &l.stars {
                // Python `from x import *` in an `__init__.py` re-exports.
                found |= self.export_in(t, name, out, walk, depth + 1);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::super::scan::{ForwardEntry, ImportedCalls, ImportedVia};
    use super::{Members, Named, MAX_LINKS};

    fn entry(name: &str) -> ForwardEntry {
        ForwardEntry {
            name: name.into(),
            index: Some(1),
            param: "a".into(),
        }
    }

    /// File `i` calls file `i - 1`'s `f{i-1}` from `f{i}`, which passes its
    /// parameter on; file `n` calls `f{n-1}` with what `last` says.
    fn relay(n: usize, last_computed: bool) -> (Vec<String>, Vec<ImportedCalls>) {
        let names: Vec<String> = (0..n).map(|i| format!("f{i}")).collect();
        let calls = (0..n)
            .map(|i| ImportedCalls {
                name: names[i].clone(),
                computed: if i + 1 == n && last_computed {
                    vec![1]
                } else {
                    Vec::new()
                },
                computed_kw: Vec::new(),
                via: if i + 1 == n {
                    Vec::new()
                } else {
                    vec![ImportedVia {
                        index: Some(1),
                        kw: None,
                        entries: vec![entry(&names[i + 1])],
                    }]
                },
            })
            .collect();
        (names, calls)
    }

    #[test]
    fn forwarder_callers_are_followed_across_files_up_to_a_limit() {
        for (n, last_computed, unknown) in [
            (1, false, false),
            (1, true, true),
            (5, false, false),
            (5, true, true),
            // Too long to follow: unknown.
            (MAX_LINKS + 1, false, true),
        ] {
            let (names, calls) = relay(n, last_computed);
            let mut named: Named = Named::new();
            for i in 0..n {
                named
                    .entry((i as u32, names[i].as_str()))
                    .or_default()
                    .push((i as u32 + 1, Some(&calls[i])));
            }
            let start = [entry(&names[0])];
            assert_eq!(
                Members::unknown_callers(0, &start, &named),
                unknown,
                "{n} {last_computed}"
            );
        }
        // A file that may do anything with the name.
        let mut named: Named = Named::new();
        named.entry((0, "f0")).or_default().push((1, None));
        assert!(Members::unknown_callers(0, &[entry("f0")], &named));
    }
}
