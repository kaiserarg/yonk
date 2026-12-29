//! The `Yonk-Refactor:` commit trailer: how a refactor is recorded in
//! history so a later merge can replay it onto code the other branch added.
//!
//! One trailer per operation, its value the operation as one line of JSON
//! (`Yonk-Refactor: {"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar"}`).
//! JSON keeps paths and default-argument expressions unambiguous; git keeps
//! trailer values on one line, and `serde_json` never writes a newline.

use super::Op;

/// The trailer key.
pub const KEY: &str = "Yonk-Refactor";

/// The trailer line for `op`.
pub fn format(op: &Op) -> String {
    // Serializing these plain enums cannot fail.
    let json = serde_json::to_string(op).unwrap_or_default();
    format!("{KEY}: {json}")
}

/// Every operation recorded in a commit message, in order. Lines that start
/// with the key but don't hold a valid operation are skipped: a hand-written
/// or future-format trailer must never break a merge.
pub fn parse(message: &str) -> Vec<Op> {
    message.lines().filter_map(parse_line).collect()
}

/// The operation on one trailer line (`Yonk-Refactor: {...}`), or the bare
/// value git prints with `%(trailers:key=Yonk-Refactor,valueonly)`.
pub fn parse_line(line: &str) -> Option<Op> {
    let line = line.trim();
    let value = match line.split_once(':') {
        Some((key, rest)) if key.trim().eq_ignore_ascii_case(KEY) => rest.trim(),
        _ if line.starts_with('{') => line,
        _ => return None,
    };
    let op: Op = serde_json::from_str(value).ok()?;
    op.validate().ok()?;
    Some(op)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refactor::SigChange;

    #[test]
    fn round_trips() {
        let ops = [
            Op::Rename {
                file: "src/lib.ts".into(),
                symbol: "foo".into(),
                to: "bar".into(),
                via: Vec::new(),
            },
            Op::Signature {
                file: "pkg/a.go".into(),
                symbol: "Run".into(),
                changes: vec![
                    SigChange::Add {
                        index: 0,
                        param: "ctx context.Context".into(),
                        arg: "context.TODO()".into(),
                    },
                    SigChange::Remove {
                        index: 2,
                        name: Some("verbose".into()),
                    },
                    SigChange::Move { from: 1, to: 2 },
                ],
                via: Vec::new(),
            },
        ];
        let msg = format!(
            "refactor: rename\n\nBody text.\n\n{}\n{}\nCo-Authored-By: x\n",
            format(&ops[0]),
            format(&ops[1])
        );
        assert_eq!(parse(&msg), ops);
        for op in &ops {
            assert!(!format(op).contains('\n'));
        }
    }

    #[test]
    fn skips_garbage() {
        assert!(parse("Yonk-Refactor: rename foo\nYonk-Refactor: {\"op\":\"nope\"}").is_empty());
        // An invalid name is rejected, not replayed.
        assert!(
            parse(r#"Yonk-Refactor: {"op":"rename","file":"a.ts","symbol":"foo","to":"a b"}"#)
                .is_empty()
        );
        // valueonly form
        assert_eq!(
            parse(r#"{"op":"rename","file":"a.py","symbol":"f","to":"g"}"#).len(),
            1
        );
    }

    /// Bead yonk-skgm: the re-exporting modules travel in the trailer as
    /// `via`; a trailer without it (recorded before) still parses, and a
    /// `via` path that leaves the repository rejects the operation.
    #[test]
    fn records_via() {
        let op = Op::Rename {
            file: "src/lib.ts".into(),
            symbol: "foo".into(),
            to: "bar".into(),
            via: vec!["src/index.ts".into()],
        };
        let line = format(&op);
        assert_eq!(
            line,
            r#"Yonk-Refactor: {"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar","via":["src/index.ts"]}"#
        );
        assert_eq!(parse_line(&line), Some(op.clone()));
        let old = parse_line(r#"{"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar"}"#)
            .expect("old trailer parses");
        assert!(old.via().is_empty());
        assert_eq!(old.with_via(vec!["src/index.ts".into()]), op);
        for bad in ["../x.ts", "/abs.ts", "", "a//b.ts", "a\\b.ts"] {
            let json = serde_json::to_string(&op.clone().with_via(vec![bad.into()])).unwrap();
            assert_eq!(parse_line(&json), None, "{bad}");
        }
    }
}
