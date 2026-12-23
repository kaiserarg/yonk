//! Rewriting parameter and argument lists for [`SigChange`]s. Language
//! agnostic: the scanners hand over [`List`]s with item spans; this module
//! only reorders item texts and keeps the list's layout (one line, or one
//! item per line with a trailing comma).

use super::scan::{List, ListItem};
use super::{Op, RefactorError, SigChange, Splice};
use crate::Language;

/// What a parameter of the definition is to its calls. One that a change
/// added is always `Plain`, even `*xs`: every call got one argument for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    /// Python's `/`, which calls don't pass.
    Slash,
    /// Collects every positional argument from its position on.
    Rest,
    /// Python's `**kw`: collects keyword arguments.
    KwRest,
}

fn kind(item: &ListItem, src: &str) -> Kind {
    let text = src.get(item.range.clone()).unwrap_or("");
    match item.spread {
        true if text.starts_with("**") => Kind::KwRest,
        true => Kind::Rest,
        false if text == "/" => Kind::Slash,
        false => Kind::Plain,
    }
}

/// `op` with each [`SigChange::Remove`]'s parameter name filled in from the
/// definition's parameter list, and turned into a [`SigChange::RemoveRest`]
/// for a rest parameter, after checking every index is in range.
pub(super) fn name_params(op: &Op, params: &List, src: &str) -> Result<Op, RefactorError> {
    let Op::Signature {
        file,
        symbol,
        changes,
        via,
    } = op
    else {
        return Ok(op.clone());
    };
    let mut names: Vec<(Option<String>, Kind)> = params
        .items
        .iter()
        .map(|i| (i.name.clone(), kind(i, src)))
        .collect();
    let mut out = Vec::with_capacity(changes.len());
    let bad = |c: &SigChange, len: usize| {
        RefactorError::BadOp(format!(
            "{c:?} is out of range: `{symbol}` has {len} parameter{} at that point ({})",
            if len == 1 { "" } else { "s" },
            src.get(params.inner.clone()).unwrap_or("").trim()
        ))
    };
    for c in changes {
        let len = names.len();
        match c {
            SigChange::Add { index, param, .. } => {
                if *index > len {
                    return Err(bad(c, len));
                }
                names.insert(*index, (param_name(param), Kind::Plain));
                out.push(c.clone());
            }
            SigChange::Remove { index, name } | SigChange::RemoveRest { index, name, .. } => {
                let index = *index;
                if index >= len {
                    return Err(bad(c, len));
                }
                let (found, kind) = names.remove(index);
                let slashes = names[..index].iter().filter(|n| n.1 == Kind::Slash);
                let first_arg = match kind {
                    Kind::Rest => Some(index - slashes.count()),
                    _ => None,
                };
                let name = name.clone().or(found);
                out.push(match (kind, c) {
                    (Kind::Rest | Kind::KwRest, _) => SigChange::RemoveRest {
                        index,
                        name,
                        first_arg,
                    },
                    (_, SigChange::Remove { .. }) => SigChange::Remove { index, name },
                    // Not a rest parameter: `rewrite_params` refuses it.
                    _ => c.clone(),
                });
            }
            SigChange::Move { from, to } => {
                if *from >= len || *to >= len {
                    return Err(bad(c, len));
                }
                let n = names.remove(*from);
                names.insert(*to, n);
                out.push(c.clone());
            }
        }
    }
    Ok(Op::Signature {
        file: file.clone(),
        symbol: symbol.clone(),
        changes: out,
        via: via.clone(),
    })
}

/// The parameter name a declaration binds: `ctx` for `ctx context.Context`,
/// `ctx: Ctx`, `*args`, `mut ctx: &Ctx`, `ctx = None`.
pub(super) fn param_name(param: &str) -> Option<String> {
    let p = param.trim().trim_start_matches(['*', '&', '.']);
    let p = p.strip_prefix("mut ").unwrap_or(p).trim_start();
    let name: String = p
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
        .collect();
    super::is_ident(&name).then_some(name)
}

const AFTER_REST: &str =
    "the change is at or after a rest parameter, which takes any number of arguments; change this signature by hand";
const AFTER_SLASH: &str =
    "the change is after the `/` in the parameter list, which calls don't pass; change this signature by hand";
const BARE_MARKER: &str =
    "the change leaves `/` or `*` with no parameter to apply to; change this signature by hand";
const NOT_REST: &str =
    "the change removes a rest parameter, but the parameter there is not one; change this signature by hand";
const REST_AS_ONE: &str =
    "the change removes one argument, but the parameter there is a rest parameter, which takes any number; change this signature by hand";
const LOST_COMMENT: &str =
    "a comment in the list has no place in the new one; rewrite this list by hand";

/// The definition's new parameter list, `Ok(None)` when unchanged, or why it
/// can't be rewritten.
pub(super) fn rewrite_params(
    src: &str,
    list: &List,
    changes: &[SigChange],
) -> Result<Option<Splice>, &'static str> {
    // Each parameter's text, whether it is a rest parameter, and what it
    // is to the calls.
    let mut items: Vec<(String, bool, Kind)> = texts(src, list)?
        .into_iter()
        .zip(&list.items)
        .map(|(text, i)| (text, i.spread, kind(i, src)))
        .collect();
    for c in changes {
        // Calls match arguments to parameters by index, which only works
        // before a rest parameter and before Python's `/`.
        let rest = items.iter().position(|i| i.1).unwrap_or(usize::MAX);
        let slash = items.iter().position(|i| i.0 == "/").unwrap_or(usize::MAX);
        match c {
            SigChange::Add { index, param, .. } => {
                if *index > items.len() {
                    return Err("the parameter position is past the end of the list");
                }
                if *index > rest {
                    return Err(AFTER_REST);
                }
                if *index > slash {
                    return Err(AFTER_SLASH);
                }
                let param = param.trim();
                items.insert(*index, (param.to_string(), is_rest(param), Kind::Plain));
            }
            SigChange::Remove { index, .. } => {
                let Some(item) = items.get(*index) else {
                    return Err("no parameter at that position");
                };
                if matches!(item.2, Kind::Rest | Kind::KwRest) {
                    return Err(REST_AS_ONE);
                }
                // Removing a rest parameter an earlier change added is
                // allowed: each call got one argument for it.
                if !item.1 {
                    if *index > rest {
                        return Err(AFTER_REST);
                    }
                    if *index >= slash {
                        return Err(AFTER_SLASH);
                    }
                }
                items.remove(*index);
            }
            SigChange::RemoveRest {
                index, first_arg, ..
            } => {
                let Some(item) = items.get(*index) else {
                    return Err("no parameter at that position");
                };
                // The calls drop their arguments from `first_arg` on, so it
                // must be where this list's rest parameter starts: a side
                // that turned `(a, /, *args)` into `(a, b, *args)` would
                // lose `b`'s argument too.
                let slashes = items[..*index].iter().filter(|i| i.2 == Kind::Slash);
                let want = match first_arg {
                    Some(n) => item.2 == Kind::Rest && *n == *index - slashes.count(),
                    None => item.2 == Kind::KwRest,
                };
                if !want {
                    return Err(NOT_REST);
                }
                items.remove(*index);
            }
            SigChange::Move { from, to } => {
                if *from >= items.len() || *to >= items.len() {
                    return Err("no parameter at that position");
                }
                let hi = *from.max(to);
                if hi >= rest {
                    return Err(AFTER_REST);
                }
                if hi >= slash {
                    return Err(AFTER_SLASH);
                }
                let it = items.remove(*from);
                items.insert(*to, it);
            }
        }
    }
    let items: Vec<String> = items.into_iter().map(|i| i.0).collect();
    // `(/, a)`, `(a, *)` and `(*, **kw)` are errors in Python that
    // tree-sitter lets through.
    let bare_star = items
        .iter()
        .position(|i| i == "*")
        .is_some_and(|k| items.get(k + 1).map_or(true, |next| next.starts_with("**")));
    if bare_star || items.first().is_some_and(|i| i == "/") {
        return Err(BARE_MARKER);
    }
    let text = layout(src, list, &items)?;
    Ok(changed(src, list, text))
}

/// Does `param` declare a rest parameter: `...xs`, `*args`, `**kw`,
/// `xs ...int`?
fn is_rest(param: &str) -> bool {
    param.starts_with("...")
        || (param.starts_with('*') && param.len() > 1)
        || param
            .split_whitespace()
            .nth(1)
            .is_some_and(|ty| ty.starts_with("..."))
}

/// One argument while a call is rewritten.
struct Arg {
    text: String,
    keyword: Option<String>,
    spread: bool,
}

/// The call's new argument list, `Ok(None)` when unchanged, or why the
/// call can't be rewritten.
#[cfg(test)]
pub(super) fn rewrite_args(
    lang: Language,
    src: &str,
    call: &List,
    changes: &[SigChange],
) -> Result<Option<Splice>, &'static str> {
    rewrite_args_nested(lang, src, call, changes, &[])
}

/// [`rewrite_args`] for a call whose arguments hold other calls to the
/// target (`foo(a, foo(b))`), already rewritten: `inner` are their splices
/// (non-overlapping, each inside the call's list). Each is applied to the
/// argument that holds it, so the call's splice composes them and replaces
/// them. A splice outside every argument is refused.
pub(super) fn rewrite_args_nested(
    lang: Language,
    src: &str,
    call: &List,
    changes: &[SigChange],
    inner: &[Splice],
) -> Result<Option<Splice>, &'static str> {
    let mut texts = texts(src, call)?;
    // Apply each argument's splices from the back, so earlier offsets hold.
    let mut sorted: Vec<&Splice> = inner.iter().collect();
    sorted.sort_by_key(|sp| std::cmp::Reverse(sp.range.start));
    for sp in sorted {
        let Some(k) = call
            .items
            .iter()
            .position(|it| it.range.start <= sp.range.start && sp.range.end <= it.range.end)
        else {
            return Err("a nested call outside the call's arguments; rewrite this call by hand");
        };
        let base = call.items[k].range.start;
        let (a, b) = (sp.range.start - base, sp.range.end - base);
        let t = &mut texts[k];
        if !(t.is_char_boundary(a) && t.is_char_boundary(b)) {
            return Err("bad span");
        }
        t.replace_range(a..b, &sp.text);
    }
    let mut args: Vec<Arg> = texts
        .into_iter()
        .zip(&call.items)
        .map(|(text, it)| Arg {
            text,
            keyword: it.name.clone(),
            spread: it.spread,
        })
        .collect();
    let python = lang.name() == "python";
    for c in changes {
        if args.iter().any(|a| a.spread) {
            return Err(
                "a spread argument hides which argument is which; rewrite this call by hand",
            );
        }
        let npos = args.iter().take_while(|a| a.keyword.is_none()).count();
        match c {
            SigChange::Add { index, param, arg } => {
                if *index <= npos {
                    args.insert(
                        *index,
                        Arg {
                            text: arg.trim().to_string(),
                            keyword: None,
                            spread: false,
                        },
                    );
                } else if python {
                    let name =
                        param_name(param).ok_or("the new parameter has no name to pass it by")?;
                    args.push(Arg {
                        text: format!("{name}={}", arg.trim()),
                        keyword: Some(name),
                        spread: false,
                    });
                } else {
                    return Err(
                        "the call passes fewer arguments than the new parameter's position",
                    );
                }
            }
            SigChange::Remove { index, name } => {
                if *index < npos {
                    args.remove(*index);
                } else if let Some(n) = name {
                    if let Some(k) = args.iter().position(|a| a.keyword.as_deref() == Some(n)) {
                        args.remove(k);
                    }
                }
            }
            SigChange::RemoveRest {
                first_arg: Some(from),
                ..
            } => {
                // Only `foo(g())`, with `g` returning several values, passes
                // fewer arguments than there are parameters in Go.
                if lang.name() == "go" && args.len() < *from {
                    return Err(
                        "the call passes several results of another call at once; rewrite this call by hand",
                    );
                }
                args.drain((*from).min(npos)..npos);
            }
            SigChange::RemoveRest {
                first_arg: None, ..
            } => {
                if args.iter().any(|a| a.keyword.is_some()) {
                    return Err(
                        "the removed `**` parameter may collect a keyword argument here; rewrite this call by hand",
                    );
                }
            }
            SigChange::Move { from, to } => {
                let (lo, hi) = (*from.min(to), *from.max(to));
                if hi < npos {
                    let a = args.remove(*from);
                    args.insert(*to, a);
                } else if lo < npos {
                    return Err("the call doesn't pass both moved arguments by position");
                }
            }
        }
    }
    let items: Vec<String> = args.into_iter().map(|a| a.text).collect();
    let text = layout(src, call, &items)?;
    // The new text can equal the source although inner calls changed:
    // swapping `foo(foo(2, 1), foo(1, 2))` gives the same text back. The
    // splice must still replace the inner ones, or they'd apply alone.
    if inner.is_empty() {
        return Ok(changed(src, call, text));
    }
    Ok(Some(Splice {
        range: call.inner.clone(),
        text,
    }))
}

/// Item texts, refusing a list whose separators hold anything but commas
/// and whitespace (a comment would be lost or duplicated).
fn texts(src: &str, list: &List) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::with_capacity(list.items.len());
    for (i, it) in list.items.iter().enumerate() {
        out.push(src.get(it.range.clone()).ok_or("bad span")?.to_string());
        if let Some(next) = list.items.get(i + 1) {
            let gap = src.get(it.range.end..next.range.start).ok_or("bad span")?;
            if !gap.chars().all(|c| c == ',' || c.is_whitespace()) {
                return Err("a comment between arguments; rewrite this list by hand");
            }
        }
    }
    Ok(out)
}

/// The splice that makes the list's inner text `text`, or `None` when it
/// already is.
fn changed(src: &str, list: &List, text: String) -> Option<Splice> {
    (src.get(list.inner.clone()) != Some(text.as_str())).then(|| Splice {
        range: list.inner.clone(),
        text,
    })
}

/// The list's inner text with `items` in it, keeping its layout: the text
/// before the first item and after the last (newlines, comments, a trailing
/// comma) and the separator between the first two. The source text itself
/// when the items are the ones it has; an error when a comment would be lost.
fn layout(src: &str, list: &List, items: &[String]) -> Result<String, &'static str> {
    const BAD: &str = "bad span";
    let inner = src.get(list.inner.clone()).ok_or(BAD)?;
    let same = items.len() == list.items.len()
        && items
            .iter()
            .zip(&list.items)
            .all(|(new, old)| src.get(old.range.clone()) == Some(new.as_str()));
    if same {
        return Ok(inner.to_string());
    }
    let blank = |s: &str| s.chars().all(|c| c == ',' || c.is_whitespace());
    let (Some(first), Some(last)) = (list.items.first(), list.items.last()) else {
        // Empty until now.
        return if blank(inner) {
            Ok(items.join(", "))
        } else {
            Err(LOST_COMMENT)
        };
    };
    let lead = src.get(list.inner.start..first.range.start).ok_or(BAD)?;
    let tail = src.get(last.range.end..list.inner.end).ok_or(BAD)?;
    if items.is_empty() {
        return if blank(lead) && blank(tail) {
            Ok(String::new())
        } else {
            Err(LOST_COMMENT)
        };
    }
    let sep = match list.items.get(1) {
        Some(second) => src
            .get(first.range.end..second.range.start)
            .ok_or(BAD)?
            .to_string(),
        None => match lead.rsplit_once('\n') {
            // One item per line: the same indentation, without a comment
            // that stands before the item.
            Some((before, line)) => {
                let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
                let cr = if before.ends_with('\r') { "\r" } else { "" };
                format!(",{cr}\n{indent}")
            }
            None => ", ".to_string(),
        },
    };
    Ok(format!("{lead}{}{tail}", items.join(&sep)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refactor::scan::ListItem;

    /// A list over `src` (which must be `(...)`) split at top-level commas.
    fn list(src: &str) -> List {
        let inner = 1..src.len() - 1;
        let mut items = Vec::new();
        let mut start = None;
        let mut depth = 0;
        let bytes = src.as_bytes();
        let push = |s: usize, e: usize, items: &mut Vec<ListItem>| {
            let t = &src[s..e];
            let ts = s + (t.len() - t.trim_start().len());
            let te = e - (t.len() - t.trim_end().len());
            if ts < te {
                let txt = &src[ts..te];
                items.push(ListItem {
                    range: ts..te,
                    name: txt.split_once('=').map(|(k, _)| k.trim().to_string()),
                    spread: txt.starts_with("..."),
                });
            }
        };
        for i in inner.clone() {
            match bytes[i] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b',' if depth == 0 => {
                    push(start.unwrap_or(i), i, &mut items);
                    start = None;
                    continue;
                }
                _ => {}
            }
            if start.is_none() {
                start = Some(i);
            }
        }
        if let Some(s) = start {
            push(s, inner.end, &mut items);
        }
        List { inner, items }
    }

    fn args(lang: Language, src: &str, changes: &[SigChange]) -> Result<String, &'static str> {
        let l = list(src);
        Ok(match rewrite_args(lang, src, &l, changes)? {
            Some(sp) => crate::refactor::apply_splices(src, vec![sp]).unwrap(),
            None => src.to_string(),
        })
    }

    fn add(index: usize, param: &str, arg: &str) -> SigChange {
        SigChange::Add {
            index,
            param: param.into(),
            arg: arg.into(),
        }
    }

    #[test]
    fn rewrites_calls() {
        let ts = Language::TypeScript;
        let py = Language::Python;
        let rm = |index, name: Option<&str>| SigChange::Remove {
            index,
            name: name.map(str::to_string),
        };
        type Case<'a> = (Language, &'a str, Vec<SigChange>, Result<&'a str, ()>);
        let cases: &[Case] = &[
            (
                ts,
                "(a, b)",
                vec![add(0, "ctx: Ctx", "ctx")],
                Ok("(ctx, a, b)"),
            ),
            (ts, "()", vec![add(0, "ctx", "ctx")], Ok("(ctx)")),
            (ts, "(a, b)", vec![add(2, "c", "1")], Ok("(a, b, 1)")),
            (ts, "(a)", vec![add(2, "c", "1")], Err(())),
            (py, "(a)", vec![add(2, "c=None", "1")], Ok("(a, c=1)")),
            (ts, "(a, b, c)", vec![rm(1, None)], Ok("(a, c)")),
            (ts, "(a)", vec![rm(0, None)], Ok("()")),
            (
                py,
                "(a, verbose=True)",
                vec![rm(1, Some("verbose"))],
                Ok("(a)"),
            ),
            (py, "(a)", vec![rm(1, Some("verbose"))], Ok("(a)")),
            (
                ts,
                "(a, b, c)",
                vec![SigChange::Move { from: 0, to: 2 }],
                Ok("(b, c, a)"),
            ),
            (ts, "(a)", vec![SigChange::Move { from: 0, to: 2 }], Err(())),
            (ts, "(...xs)", vec![add(0, "c", "1")], Err(())),
            (
                ts,
                "(\n    a,\n    b,\n)",
                vec![add(1, "x", "x")],
                Ok("(\n    a,\n    x,\n    b,\n)"),
            ),
            (
                ts,
                "(\n    a\n)",
                vec![add(1, "x", "x")],
                Ok("(\n    a,\n    x\n)"),
            ),
        ];
        for (lang, src, changes, want) in cases {
            let got = args(*lang, src, changes);
            match want {
                Ok(w) => assert_eq!(got.as_deref(), Ok(*w), "{src} {changes:?}"),
                Err(()) => assert!(got.is_err(), "{src} {changes:?} -> {got:?}"),
            }
        }
    }

    #[test]
    fn composes_nested_splices() {
        let ts = Language::TypeScript;
        // `(a, foo(b, c))` with the inner `b, c` already rewritten to `c, b`.
        let src = "(a, foo(b, c))";
        let l = list(src);
        let inner = Splice {
            range: 8..12,
            text: "c, b".into(),
        };
        let swap = [SigChange::Move { from: 0, to: 1 }];
        let sp = rewrite_args_nested(ts, src, &l, &swap, std::slice::from_ref(&inner))
            .unwrap()
            .unwrap();
        assert_eq!(sp.range, 1..src.len() - 1);
        assert_eq!(sp.text, "foo(c, b), a");
        // The outer list unchanged, the inner rewrite still comes through.
        let none: [SigChange; 0] = [];
        let sp = rewrite_args_nested(ts, src, &l, &none, std::slice::from_ref(&inner))
            .unwrap()
            .unwrap();
        assert_eq!(sp.text, "a, foo(c, b)");
        // A splice outside every argument (in a separator) is refused.
        let gap = Splice {
            range: 2..3,
            text: ";".into(),
        };
        assert!(rewrite_args_nested(ts, src, &l, &swap, &[gap]).is_err());
    }

    #[test]
    fn refuses_comment_between_items() {
        let src = "(a, /* c */ b)";
        let l = List {
            inner: 1..src.len() - 1,
            items: vec![
                ListItem {
                    range: 1..2,
                    name: None,
                    spread: false,
                },
                ListItem {
                    range: 12..13,
                    name: None,
                    spread: false,
                },
            ],
        };
        assert!(rewrite_args(Language::TypeScript, src, &l, &[add(0, "x", "x")]).is_err());
    }

    /// `src` (a `(...)` list) with its items at the given texts, in order.
    fn list_of(src: &str, items: &[&str]) -> List {
        let mut at = 1;
        let items = items
            .iter()
            .map(|t| {
                let start = at + src[at..].find(t).expect("item in the list");
                at = start + t.len();
                ListItem {
                    range: start..at,
                    name: param_name(t),
                    spread: is_rest(t),
                }
            })
            .collect();
        List {
            inner: 1..src.len() - 1,
            items,
        }
    }

    /// [`list_of`] for a call: its arguments have no names.
    fn args_of(src: &str, items: &[&str]) -> List {
        let mut l = list_of(src, items);
        l.items.iter_mut().for_each(|i| i.name = None);
        l
    }

    fn params(src: &str, items: &[&str], changes: &[SigChange]) -> Result<String, &'static str> {
        let l = list_of(src, items);
        let op = Op::Signature {
            file: "lib".into(),
            symbol: "foo".into(),
            changes: changes.to_vec(),
            via: Vec::new(),
        };
        let Ok(Op::Signature { changes, .. }) = name_params(&op, &l, src) else {
            return Err("out of range");
        };
        let sp = rewrite_params(src, &l, &changes)?;
        Ok(sp.map_or_else(|| src.to_string(), |sp| format!("({})", sp.text)))
    }

    fn rm(index: usize) -> SigChange {
        SigChange::Remove { index, name: None }
    }

    fn mv(from: usize, to: usize) -> SigChange {
        SigChange::Move { from, to }
    }

    #[test]
    fn swapped_nested_calls_keep_the_outer_splice() {
        // The inner calls are already swapped; swapping the outer one gives
        // the source text back, which must still replace the inner splices.
        let src = "(foo(2, 1), foo(1, 2))";
        let l = args_of(src, &["foo(2, 1)", "foo(1, 2)"]);
        let inner = [(5..9, "1, 2"), (16..20, "2, 1")].map(|(range, text)| Splice {
            range,
            text: text.into(),
        });
        let sp = rewrite_args_nested(Language::TypeScript, src, &l, &[mv(0, 1)], &inner).unwrap();
        assert_eq!(
            sp,
            Some(Splice {
                range: l.inner.clone(),
                text: src[1..src.len() - 1].into()
            })
        );
    }

    #[test]
    fn keeps_comments_and_spacing() {
        type Case<'a> = (&'a str, &'a [&'a str], Vec<SigChange>, Option<&'a str>);
        let cases: &[Case] = &[
            // A comment before the only item is not part of the separator.
            (
                "(\n    /* c */ a\n)",
                &["a"],
                vec![add(1, "x", "x")],
                Some("(\n    /* c */ a,\n    x\n)"),
            ),
            (
                "(\r\n\ta\r\n)",
                &["a"],
                vec![add(0, "x", "x")],
                Some("(\r\n\tx,\r\n\ta\r\n)"),
            ),
            (
                "(/* c */ a)",
                &["a"],
                vec![add(1, "x", "x")],
                Some("(/* c */ a, x)"),
            ),
            // A comment with no item left, or none to begin with.
            ("(/* c */ a)", &["a"], vec![rm(0)], None),
            ("(a /* c */)", &["a"], vec![rm(0)], None),
            ("(/* c */)", &[], vec![add(0, "x", "x")], None),
            (
                "(/* c */)",
                &[],
                vec![add(0, "x", "x"), rm(0)],
                Some("(/* c */)"),
            ),
            ("(\n    a,\n)", &["a"], vec![rm(0)], Some("()")),
            ("(\n)", &[], vec![add(0, "x", "x")], Some("(x)")),
            // Changes that cancel out keep uneven spacing.
            (
                "(a, b,  c)",
                &["a", "b", "c"],
                vec![mv(0, 1), mv(1, 0)],
                Some("(a, b,  c)"),
            ),
            (
                "(a, b,  c)",
                &["a", "b", "c"],
                vec![add(3, "x", "x"), rm(3)],
                Some("(a, b,  c)"),
            ),
        ];
        for (src, items, changes, want) in cases {
            let got = params(src, items, changes).ok();
            assert_eq!(got.as_deref(), *want, "params {src:?} {changes:?}");
            let l = args_of(src, items);
            let got = rewrite_args(Language::TypeScript, src, &l, changes)
                .ok()
                .map(|sp| sp.map_or_else(|| src.to_string(), |sp| format!("({})", sp.text)));
            assert_eq!(got.as_deref(), *want, "args {src:?} {changes:?}");
        }
    }

    #[test]
    fn rest_parameters_and_python_markers() {
        type Case<'a> = (&'a str, &'a [&'a str], Vec<SigChange>, Option<&'a str>);
        let rest: &[&str] = &["a", "b", "*args", "c=1"];
        let slash: &[&str] = &["a", "b", "/", "c"];
        let star: &[&str] = &["a", "*", "b"];
        let (r, s, k) = ("(a, b, *args, c=1)", "(a, b, /, c)", "(a, *, b)");
        let x = |i| add(i, "x", "x");
        let cases: &[Case] = &[
            (r, rest, vec![x(2)], Some("(a, b, x, *args, c=1)")),
            (r, rest, vec![x(3)], None),
            (r, rest, vec![rm(1)], Some("(a, *args, c=1)")),
            (r, rest, vec![rm(2)], Some("(a, b, c=1)")),
            (r, rest, vec![rm(3)], None),
            (r, rest, vec![rm(2), rm(2)], Some("(a, b)")),
            (r, rest, vec![mv(1, 0)], Some("(b, a, *args, c=1)")),
            (r, rest, vec![mv(2, 0)], None),
            (r, rest, vec![mv(0, 3)], None),
            // A rest parameter that an earlier change added.
            ("(a)", &["a"], vec![add(1, "*xs", "1"), x(2)], None),
            ("(a)", &["a"], vec![add(1, "...xs", "1"), x(2)], None),
            (
                "(a int)",
                &["a int"],
                vec![add(1, "xs ...int", "1"), x(2)],
                None,
            ),
            (s, slash, vec![x(2)], Some("(a, b, x, /, c)")),
            (s, slash, vec![x(3)], None),
            (s, slash, vec![rm(0)], Some("(b, /, c)")),
            (s, slash, vec![rm(0), rm(0)], None),
            (s, slash, vec![rm(2)], None),
            (s, slash, vec![rm(3)], None),
            (s, slash, vec![mv(0, 1)], Some("(b, a, /, c)")),
            (s, slash, vec![mv(0, 3)], None),
            (k, star, vec![x(1)], Some("(a, x, *, b)")),
            (k, star, vec![x(2)], Some("(a, *, x, b)")),
            (k, star, vec![rm(2)], None),
            ("(*, b, **kw)", &["*", "b", "**kw"], vec![rm(1)], None),
        ];
        for (src, items, changes, want) in cases {
            let got = params(src, items, changes).ok();
            assert_eq!(got.as_deref(), *want, "{src} {changes:?}");
        }
    }

    #[test]
    fn names_params() {
        assert_eq!(param_name("ctx context.Context").as_deref(), Some("ctx"));
        assert_eq!(param_name("mut ctx: &Ctx").as_deref(), Some("ctx"));
        assert_eq!(param_name("*args").as_deref(), Some("args"));
        assert_eq!(
            param_name("verbose: bool = False").as_deref(),
            Some("verbose")
        );
        assert_eq!(param_name("{ a }"), None);
    }

    /// `foo` with `params` and its calls, one per line, in one file.
    fn one_file(lang: Language, params: &str, calls: &[&str]) -> (&'static str, String) {
        let each =
            |line: &dyn Fn(&str) -> String| calls.iter().map(|c| line(c)).collect::<String>();
        match lang.name() {
            "python" => (
                "lib.py",
                format!(
                    "def foo{params}:\n    pass\n{}",
                    each(&|c| format!("{c}\n"))
                ),
            ),
            "go" => (
                "m/a.go",
                format!(
                    "package m\n\nfunc foo{params} int {{ return 0 }}\n\nfunc u() {{\n{}}}\n",
                    each(&|c| format!("\t_ = {c}\n"))
                ),
            ),
            _ => (
                "src/lib.ts",
                format!(
                    "export function foo{params} {{}}\n{}",
                    each(&|c| format!("{c};\n"))
                ),
            ),
        }
    }

    fn plan_one(
        path: &str,
        text: &str,
        changes: Vec<SigChange>,
    ) -> Result<crate::refactor::Plan, RefactorError> {
        let op = Op::Signature {
            file: path.into(),
            symbol: "foo".into(),
            changes,
            via: Vec::new(),
        };
        crate::refactor::plan(&[crate::refactor::SourceFile { path, text }], &op)
    }

    /// Plan `changes` on [`one_file`]: the file must become the one with
    /// `want`'s parameters and call, or be refused when `want` is `None`.
    fn check_one(
        lang: Language,
        (params, call): (&str, &str),
        changes: Vec<SigChange>,
        want: Option<(&str, &str)>,
    ) {
        let (path, text) = one_file(lang, params, &[call]);
        let got = plan_one(path, &text, changes.clone());
        match want {
            Some((params, call)) => {
                let want = one_file(lang, params, &[call]).1;
                let got = got.map(|p| p.changes[0].new_text.clone());
                assert_eq!(got, Ok(want), "{text} {changes:?}");
            }
            None => assert!(
                matches!(got, Err(RefactorError::CannotRewrite { .. })),
                "{text} {changes:?} -> {got:?}"
            ),
        }
    }

    #[test]
    fn removes_every_collected_argument() {
        let langs = [
            (Language::TypeScript, "(a, ...rest)", "(a)", "foo(1, ...w)"),
            (Language::Python, "(a, *args)", "(a)", "foo(1, *w)"),
            (
                Language::Go,
                "(a int, xs ...int)",
                "(a int)",
                "foo(1, w...)",
            ),
        ];
        for (lang, old, new, spread) in langs {
            for call in [
                "foo(1)",
                "foo(1, 2)",
                "foo(1, 2, 3, 4)",
                "foo(1, foo(2, 3), 4)",
            ] {
                check_one(lang, (old, call), vec![rm(1)], Some((new, "foo(1)")));
            }
            check_one(lang, (old, spread), vec![rm(1)], None);
        }
    }

    #[test]
    fn removes_rest_among_other_parameters() {
        let (ts, py, go) = (Language::TypeScript, Language::Python, Language::Go);
        type Case<'a> = (
            Language,
            (&'a str, &'a str),
            Vec<SigChange>,
            Option<(&'a str, &'a str)>,
        );
        let cases: &[Case] = &[
            (
                py,
                ("(a, *args, c=1)", "foo(1, 2, 3, c=4)"),
                vec![rm(1)],
                Some(("(a, c=1)", "foo(1, c=4)")),
            ),
            // Then the parameter after it, passed by keyword.
            (
                py,
                ("(a, *args, c=1)", "foo(1, 2, 3, c=4)"),
                vec![rm(1), rm(1)],
                Some(("(a)", "foo(1)")),
            ),
            // Calls don't pass `/`.
            (
                py,
                ("(a, /, b, *args)", "foo(1, 2, 3, 4)"),
                vec![rm(3)],
                Some(("(a, /, b)", "foo(1, 2)")),
            ),
            // Fewer arguments than there are parameters before it.
            (
                py,
                ("(a, b=2, *args)", "foo(1)"),
                vec![rm(2)],
                Some(("(a, b=2)", "foo(1)")),
            ),
            (
                py,
                ("(a, **kw)", "foo(1)"),
                vec![rm(1)],
                Some(("(a)", "foo(1)")),
            ),
            (py, ("(a, **kw)", "foo(1, x=2)"), vec![rm(1)], None),
            (py, ("(a, **kw)", "foo(1, **w)"), vec![rm(1)], None),
            (
                ts,
                ("(a, ...rest)", "foo(1, 2, 3)"),
                vec![add(0, "x", "0"), rm(2)],
                Some(("(x, a)", "foo(0, 1)")),
            ),
            (
                ts,
                ("(...rest)", "foo(1, 2, 3)"),
                vec![rm(0)],
                Some(("()", "foo()")),
            ),
            // `foo(g())` passes every result of `g`.
            (
                go,
                ("(a int, b int, xs ...int)", "foo(g())"),
                vec![rm(2)],
                None,
            ),
        ];
        for (lang, from, changes, want) in cases {
            check_one(*lang, *from, changes.clone(), *want);
        }
    }

    #[test]
    fn an_added_rest_parameter_stands_for_one_argument() {
        let (path, text) = one_file(Language::TypeScript, "(a)", &["foo(1)"]);
        let plan = plan_one(path, &text, vec![add(1, "...xs", "2"), rm(1)]).unwrap();
        assert_eq!(plan.changes, []);
        let Op::Signature { changes, .. } = &plan.op else {
            panic!("{:?}", plan.op);
        };
        assert!(matches!(&changes[1], SigChange::Remove { index: 1, .. }));
    }

    #[test]
    fn a_recorded_removal_replays_on_a_caller() {
        use crate::refactor::{apply_to_file, trailer};
        let (path, text) = one_file(Language::TypeScript, "(a, ...rest)", &[]);
        let op = plan_one(path, &text, vec![rm(1)]).unwrap().op;
        assert_eq!(
            op.summary(),
            "change signature of src/lib.ts::foo: remove rest parameter `rest`"
        );
        let op = trailer::parse_line(&trailer::format(&op)).expect("the trailer parses");
        let caller = |call: &str| format!("import {{ foo }} from './lib';\n{call};\n");
        assert_eq!(
            apply_to_file(&op, "src/app.ts", &caller("foo(1, 2, 3, 4)")),
            Ok(Some(caller("foo(1)")))
        );
        assert!(apply_to_file(&op, "src/app.ts", &caller("foo(1, ...w)")).is_err());
        // The other branch made it an ordinary parameter.
        let (_, plain) = one_file(Language::TypeScript, "(a, rest)", &[]);
        assert!(apply_to_file(&op, path, &plain).is_err());
        // A trailer recorded before `RemoveRest` can't say it.
        let old = Op::Signature {
            file: path.into(),
            symbol: "foo".into(),
            changes: vec![rm(1)],
            via: Vec::new(),
        };
        assert!(apply_to_file(&old, path, &text).is_err());
    }

    #[test]
    fn a_rest_position_from_a_trailer_is_not_trusted() {
        let far = |first_arg| SigChange::RemoveRest {
            index: usize::MAX,
            name: None,
            first_arg,
        };
        for from in [Some(usize::MAX), None] {
            let got = args(Language::TypeScript, "(a, b)", &[far(from)]);
            assert_eq!(got.as_deref(), Ok("(a, b)"));
            assert!(params("(a)", &["a"], &[far(from)]).is_err());
            let l = list_of("(a)", &["a"]);
            assert!(rewrite_params("(a)", &l, &[far(from)]).is_err());
        }
        assert!(args(Language::Go, "(a, b)", &[far(Some(usize::MAX))]).is_err());
    }

    /// The recorded position must be where this definition's rest parameter
    /// starts collecting: the other branch may have changed what comes before.
    #[test]
    fn a_rest_position_must_match_the_definition() {
        let cases: [(&str, &[&str], usize, bool); 5] = [
            ("(a, ...rest)", &["a", "...rest"], 0, false),
            ("(a, ...rest)", &["a", "...rest"], 1, true),
            // Recorded on `(a, /, *args)`.
            ("(a, b, *args)", &["a", "b", "*args"], 1, false),
            ("(a, b, *args)", &["a", "b", "*args"], 2, true),
            ("(a, /, *args)", &["a", "/", "*args"], 1, true),
        ];
        for (src, items, first_arg, ok) in cases {
            let change = SigChange::RemoveRest {
                index: items.len() - 1,
                name: None,
                first_arg: Some(first_arg),
            };
            let got = rewrite_params(src, &list_of(src, items), &[change]);
            assert_eq!(got.is_ok(), ok, "{src} {first_arg}: {got:?}");
        }
    }
}
