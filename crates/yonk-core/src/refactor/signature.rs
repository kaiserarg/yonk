//! Rewriting parameter and argument lists for [`SigChange`]s. Language
//! agnostic: the scanners hand over [`List`]s with item spans; this module
//! only reorders item texts and keeps the list's layout (one line, or one
//! item per line with a trailing comma).

use super::scan::List;
use super::{Op, RefactorError, SigChange, Splice};
use crate::Language;

/// `op` with each [`SigChange::Remove`]'s parameter name filled in from the
/// definition's parameter list, after checking every index is in range.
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
    let mut names: Vec<Option<String>> = params.items.iter().map(|i| i.name.clone()).collect();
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
                names.insert(*index, param_name(param));
                out.push(c.clone());
            }
            SigChange::Remove { index, name } => {
                if *index >= len {
                    return Err(bad(c, len));
                }
                let found = names.remove(*index);
                out.push(SigChange::Remove {
                    index: *index,
                    name: name.clone().or(found),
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

/// The definition's new parameter list, or `None` when unchanged.
pub(super) fn rewrite_params(
    src: &str,
    list: &List,
    changes: &[SigChange],
) -> Result<Option<Splice>, &'static str> {
    let mut items: Vec<String> = texts(src, list)?;
    for c in changes {
        match c {
            SigChange::Add { index, param, .. } => {
                if *index > items.len() {
                    return Err("the parameter position is past the end of the list");
                }
                items.insert(*index, param.trim().to_string());
            }
            SigChange::Remove { index, .. } => {
                if *index >= items.len() {
                    return Err("no parameter at that position");
                }
                items.remove(*index);
            }
            SigChange::Move { from, to } => {
                if *from >= items.len() || *to >= items.len() {
                    return Err("no parameter at that position");
                }
                let it = items.remove(*from);
                items.insert(*to, it);
            }
        }
    }
    Ok(layout(src, list, items))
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
    // With inner rewrites, the new text differs from the source whenever
    // any of them changed something, even if this call's own list did not.
    Ok(layout(
        src,
        call,
        args.into_iter().map(|a| a.text).collect(),
    ))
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

/// Splice the list's inner text with `items`, keeping its layout: the text
/// before the first item and after the last (newlines, a trailing comma) and
/// the separator between the first two. `None` when nothing changes.
fn layout(src: &str, list: &List, items: Vec<String>) -> Option<Splice> {
    let inner = src.get(list.inner.clone())?;
    let text = match (list.items.first(), list.items.last()) {
        (Some(first), Some(last)) if !items.is_empty() => {
            let lead = src.get(list.inner.start..first.range.start)?;
            let tail = src.get(last.range.end..list.inner.end)?;
            let sep = match list.items.get(1) {
                Some(second) => src.get(first.range.end..second.range.start)?.to_string(),
                None if lead.contains('\n') => format!(",{}", &lead[lead.rfind('\n')?..]),
                None => ", ".to_string(),
            };
            format!("{lead}{}{tail}", items.join(&sep))
        }
        (Some(_), _) => String::new(),
        (None, _) => {
            if items.is_empty() {
                return None;
            }
            items.join(", ")
        }
    };
    (text != inner).then(|| Splice {
        range: list.inner.clone(),
        text,
    })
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
}
