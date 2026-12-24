//! What the merge driver asks git about the merge as a whole, asked once per
//! `git merge` instead of once per file (bead yonk-lzj8f).
//!
//! Git starts one driver process per file, and each needs the merge base
//! and the `Yonk-Refactor:` operations of both sides. Those depend only on
//! the merge, and walking history for them took most of a driver call in a
//! large repository. The first call that needs one saves it in
//! `<git-dir>/yonk/merge-facts`; the later calls of the same git run read it.
//!
//! A wrong base or a lost operation could merge wrongly, so the file is all
//! or nothing. Its key names both commits, git's process and the index lock
//! git holds for the run ([`merge_cmd::facts_run`]), so no other run reuses
//! it, and anything unexpected in it is a miss, answered by git as if there
//! were no file. Failures are never saved. One item per line:
//!
//! ```text
//! yonk-merge-facts 1
//! key<TAB><the run's key>
//! base<TAB><merge base id>
//! ops                                   (once the operations are known)
//! ours<TAB>Yonk-Refactor: {json}        (one per operation, oldest first)
//! theirs<TAB>Yonk-Refactor: {json}
//! end
//! ```

use std::path::{Path, PathBuf};

use yonk_core::refactor::trailer;

use crate::merge_cmd::{self, full_hex};
use crate::refactor_replay::SideOps;

const HEADER: &str = "yonk-merge-facts 1";

/// The saved facts of the merge in progress.
#[derive(Debug, Default)]
pub struct MergeFacts {
    /// Where they are saved; `None` when the git run can't be told from
    /// another, and then every fact is computed.
    file: Option<PathBuf>,
    /// Whether new facts may be saved (not in a dry run).
    write: bool,
    key: String,
    base: Option<String>,
    ops: Option<SideOps>,
}

impl MergeFacts {
    /// The facts earlier driver calls of this git run saved, if any.
    /// `write`: save the ones computed here for the later calls.
    pub fn open(write: bool) -> Self {
        match merge_cmd::facts_run() {
            Some((git_dir, key)) => Self::at(git_dir.join("yonk").join("merge-facts"), key, write),
            None => Self::default(),
        }
    }

    fn at(file: PathBuf, key: String, write: bool) -> Self {
        let (base, ops) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| parse(&text, &key))
            .map_or((None, None), |(base, ops)| (Some(base), ops));
        MergeFacts {
            file: Some(file),
            write,
            key,
            base,
            ops,
        }
    }

    /// The merge base of the two sides, from `compute` when it isn't saved.
    pub fn base(&mut self, compute: impl FnOnce() -> Option<String>) -> Option<String> {
        if self.base.is_none() {
            self.base = Some(compute()?);
            self.save();
        }
        self.base.clone()
    }

    /// Both sides' recorded operations since the merge base, from `compute`
    /// when they aren't saved. No operations is an answer too, and saved.
    pub fn ops(&mut self, compute: impl FnOnce() -> Option<SideOps>) -> Option<SideOps> {
        if self.ops.is_none() {
            self.ops = Some(compute()?);
            self.save();
        }
        self.ops.clone()
    }

    /// Best effort: without the file the next call asks git again.
    fn save(&self) {
        let (Some(file), true, Some(base)) = (&self.file, self.write, &self.base) else {
            return;
        };
        if full_hex(base) {
            let _ = store(file, &render(&self.key, base, self.ops.as_ref()));
        }
    }
}

/// Write to a temp file and rename it, so a reader never sees half.
fn store(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_file_name(format!("merge-facts.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, file))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

fn render(key: &str, base: &str, ops: Option<&SideOps>) -> String {
    let mut lines = vec![
        HEADER.to_owned(),
        format!("key\t{key}"),
        format!("base\t{base}"),
    ];
    if let Some(ops) = ops {
        lines.push("ops".to_owned());
        for (side, ops) in [("ours", &ops.ours), ("theirs", &ops.theirs)] {
            lines.extend(
                ops.iter()
                    .map(|op| format!("{side}\t{}", trailer::format(op))),
            );
        }
    }
    lines.push("end\n".to_owned());
    lines.join("\n")
}

/// The merge base and operations in `text`, or `None` unless every line is
/// as [`render`] writes it, for the run `key`.
fn parse(text: &str, key: &str) -> Option<(String, Option<SideOps>)> {
    let mut lines = text.strip_suffix("\nend\n")?.split('\n');
    if lines.next()? != HEADER || lines.next()?.strip_prefix("key\t")? != key {
        return None;
    }
    let base = lines.next()?.strip_prefix("base\t")?;
    if !full_hex(base) {
        return None;
    }
    let ops = match lines.next() {
        None => None,
        Some("ops") => {
            let mut ops = SideOps::default();
            for line in lines {
                let (side, op) = line.split_once('\t')?;
                let op = trailer::parse_line(op)?;
                match side {
                    "ours" => ops.ours.push(op),
                    "theirs" => ops.theirs.push(op),
                    _ => return None,
                }
            }
            Some(ops)
        }
        Some(_) => return None,
    };
    Some((base.to_owned(), ops))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use yonk_core::refactor::{Op, SigChange};

    const KEY: &str = "aaa GITHEAD_bbb=theirs pid=42 lock=7";

    fn oid() -> String {
        "0123456789abcdef0123456789abcdef01234567".to_owned()
    }

    fn some_ops() -> SideOps {
        let rename = |symbol: &str, to: &str| Op::Rename {
            file: "src/lib.ts".into(),
            symbol: symbol.into(),
            to: to.into(),
            via: vec!["src/index.ts".into()],
        };
        SideOps {
            ours: vec![rename("foo", "bar"), rename("bar", "baz")],
            theirs: vec![Op::Signature {
                file: "a b/lib.ts".into(),
                symbol: "run".into(),
                changes: vec![SigChange::Add {
                    index: 0,
                    param: "sep: string".into(),
                    arg: "\"\t\n\"".into(),
                }],
                via: Vec::new(),
            }],
        }
    }

    #[test]
    fn round_trips() {
        for (name, ops) in [
            ("rename and signature", Some(some_ops())),
            ("no operations", Some(SideOps::default())),
            ("base only", None),
        ] {
            let text = render(KEY, &oid(), ops.as_ref());
            assert_eq!(parse(&text, KEY), Some((oid(), ops)), "{name}\n{text}");
        }
    }

    #[test]
    fn anything_unexpected_is_a_miss() {
        let good = render(KEY, &oid(), Some(&some_ops()));
        let bad_op = r#"{"op":"rename","file":"a.ts","symbol":"foo","to":"a b"}"#;
        let cases = [
            ("empty", String::new()),
            ("junk", "junk\n\0\n".to_owned()),
            ("another version", good.replacen("facts 1", "facts 2", 1)),
            ("another key", good.replacen("lock=7", "lock=8", 1)),
            ("short base", good.replacen(&oid(), "0123", 1)),
            (
                "base not hex",
                good.replacen(&oid(), &oid().replace('0', "g"), 1),
            ),
            ("no base", good.replacen("base\t", "bose\t", 1)),
            ("no ops line", good.replacen("\nops\n", "\n", 1)),
            ("unknown side", good.replacen("\ntheirs\t", "\nother\t", 1)),
            ("blank line", good.replacen("\nops\n", "\nops\n\n", 1)),
            (
                "invalid operation",
                good.replacen("\nend\n", &format!("\nours\t{bad_op}\nend\n"), 1),
            ),
            ("text after the end", format!("{good}more\n")),
        ];
        for (name, text) in cases {
            assert_ne!(text, good, "{name}: the case changes nothing");
            assert_eq!(parse(&text, KEY), None, "{name}");
        }
        // Cut short anywhere, line boundaries included.
        for i in (0..good.len()).filter(|&i| good.is_char_boundary(i)) {
            assert_eq!(parse(&good[..i], KEY), None, "cut at byte {i}");
        }
    }

    #[test]
    fn saves_each_answer_once_for_the_same_key() {
        let dir = TempDir::new("merge-facts");
        let file = dir.join("yonk/merge-facts");
        let open = |key: &str| MergeFacts::at(file.clone(), key.to_owned(), true);

        assert_eq!(open(KEY).base(|| Some(oid())), Some(oid()));
        // The base is saved, the operations are still to be asked for.
        let mut facts = open(KEY);
        assert_eq!(facts.base(|| panic!("the base is saved")), Some(oid()));
        assert_eq!(facts.ops(|| Some(some_ops())), Some(some_ops()));
        assert_eq!(
            open(KEY).ops(|| panic!("the operations are saved")),
            Some(some_ops())
        );

        // Another run starts afresh, and an empty answer is saved.
        let mut facts = open("another run");
        let other = oid().replace('0', "f");
        assert_eq!(facts.base(|| Some(other.clone())), Some(other.clone()));
        assert_eq!(
            facts.ops(|| Some(SideOps::default())),
            Some(SideOps::default())
        );
        let mut facts = open("another run");
        assert_eq!(facts.base(|| panic!("saved")), Some(other));
        assert_eq!(facts.ops(|| panic!("saved")), Some(SideOps::default()));
        // No temp file stays behind.
        assert_eq!(std::fs::read_dir(dir.join("yonk")).unwrap().count(), 1);
    }

    #[test]
    fn a_failure_or_a_dry_run_saves_nothing() {
        let dir = TempDir::new("merge-facts-none");
        let file = dir.join("yonk/merge-facts");
        let open = |write| MergeFacts::at(file.clone(), KEY.to_owned(), write);

        assert_eq!(open(true).base(|| None), None);
        assert_eq!(open(true).ops(|| None), None);
        // An answer that is no object id is passed on, never saved.
        assert_eq!(open(true).base(|| Some("abc".into())), Some("abc".into()));
        let mut dry = open(false);
        assert_eq!(dry.base(|| Some(oid())), Some(oid()));
        assert_eq!(dry.ops(|| Some(some_ops())), Some(some_ops()));
        assert!(!file.exists());

        // A failed lookup of the operations keeps the saved base.
        let mut facts = open(true);
        facts.base(|| Some(oid()));
        assert_eq!(facts.ops(|| None), None);
        assert_eq!(open(true).ops(|| Some(some_ops())), Some(some_ops()));
    }
}
