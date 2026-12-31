//! A C# `using` that one side removed, with its last use, while the other side
//! added code that may need it. Git and the entity merge both drop the `using`
//! and keep the new code, which doesn't compile.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const BASE: &str = "\
using System;
using System.IO;
using System.Net;

namespace App;

class C
{
    string Old(string p)
    {
        return File.ReadAllText(p);
    }

    int Keep(string p)
    {
        return Helper.Size(p) + p.Trim().Length;
    }

    int Last(int n)
    {
        return n;
    }
}
";
const OLD: &str = "    string Old(string p)
    {
        return File.ReadAllText(p);
    }

";
const LAST: &str = "        return n;\n";

/// `BASE` with `lost` for `using System.IO;`, and `old` in place of `Old`.
fn base(lost: &str, old: &str) -> String {
    BASE.replace("using System.IO;\n", lost).replace(OLD, old)
}

fn report(texts: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    let [base, ours, theirs] = texts;
    merge_files_report(Path::new("C.cs"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with both diffs and both line endings. `check`
/// is told whether the first side is ours.
fn each_way([base, a, b]: [&str; 3], mut check: impl FnMut(&str, bool, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for crlf in [false, true] {
            let text = |t: &str| match crlf {
                true => t.replace('\n', "\r\n"),
                false => t.to_owned(),
            };
            let [base, a, b] = [base, a, b].map(text);
            for first in [true, false] {
                let (ours, theirs) = if first { (&a, &b) } else { (&b, &a) };
                let how = format!("{diff:?}, CRLF {crlf}, first is ours {first}");
                check(&how, first, report([&base, ours, theirs], diff).outcome);
            }
        }
    }
}

/// Merge the side that removes `lost` and `old` with the one that writes
/// `new` in another method.
fn removed(lost: &str, old: &str, new: &str) -> [String; 3] {
    let base = base(lost, old);
    let ours = base.replacen(lost, "", 1);
    let ours = if old.is_empty() {
        ours
    } else {
        ours.replacen(old, "", 1)
    };
    let theirs = base.replacen(LAST, new, 1);
    assert_ne!(ours, base);
    assert_ne!(theirs, base);
    [base, ours, theirs]
}

fn conflicts(name: &str, [base, ours, theirs]: [&str; 3]) {
    each_way([base, ours, theirs], |how, _, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{name} ({how}) merges clean:\n{text}");
        }
    });
}

fn clean(name: &str, [base, ours, theirs]: [&str; 3]) {
    each_way([base, ours, theirs], |how, _, got| {
        if let MergeOutcome::Conflict { merged, .. } = got {
            panic!("{name} ({how}) conflicts:\n{merged}");
        }
    });
}

fn strs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

#[test]
fn only_the_removed_using_conflicts() {
    let new = "        return File.Exists(\"a\") ? n : 0;\n";
    let texts = removed("using System.IO;\n", OLD, new);
    each_way(strs(&texts), |how, first, got| {
        let MergeOutcome::Conflict { merged, conflicts } = got else {
            panic!("clean ({how})");
        };
        let block = if first {
            "<<<<<<< ours\n=======\nusing System.IO;\n>>>>>>> theirs\n"
        } else {
            "<<<<<<< ours\nusing System.IO;\n=======\n>>>>>>> theirs\n"
        };
        let want = texts[1]
            .replace("using System;\n", &format!("using System;\n{block}"))
            .replace(LAST, new);
        assert_eq!(merged.replace("\r\n", "\n"), want, "{how}");
        assert_eq!(conflicts, 1, "{how}");
    });
    let got = report(strs(&texts), DiffAlgorithm::Histogram);
    assert_eq!(got.line_conflicts, Some(0));
    assert!(got.refused_clean);
}

#[test]
fn new_code_that_may_need_the_removed_using_conflicts() {
    let io = "using System.IO;\n";
    for (name, lost, old, new) in [
        ("another type", io, OLD, "return Path.Combine(\"a\", \"b\").Length;"),
        ("a type in a declaration", io, OLD, "FileInfo f = null; return n;"),
        ("a type argument", io, OLD, "return Helper.Size<FileInfo>(null);"),
        ("new", io, OLD, "return new FileInfo(\"a\").Length;"),
        ("typeof", io, OLD, "return typeof(FileInfo).Name.Length;"),
        ("nameof", io, OLD, "return nameof(FileInfo).Length;"),
        ("a pattern", io, OLD, "return Helper.X is FileInfo ? 1 : n;"),
        ("a pattern with or", io, OLD, "return Helper.X is FileInfo or null ? 1 : n;"),
        ("a cast", io, OLD, "return ((FileInfo)Helper.X).Length;"),
        ("catch", io, OLD, "try { return n; } catch (IOException) { return 0; }"),
        ("a nested type", io, OLD, "FileInfo.Kind k = default; return n;"),
        ("a using nothing used", io, "", "return File.Exists(\"a\") ? 1 : n;"),
        ("an extension method", "using System.Linq;\n", "", "return \"a\".First();"),
        ("after a ?", "using System.Linq;\n", "", "return \"a\"?.First() ?? n;"),
        ("a query", "using System.Linq;\n", "", "var q = from c in \"a\" select c; return n;"),
        ("static, a method", "using static System.Math;\n", "", "return Max(n, 1);"),
        ("static, a value", "using static System.Int32;\n", "", "return MaxValue;"),
        ("an alias", "using F = System.IO.File;\n", "", "return F.Exists(\"a\") ? 1 : n;"),
        ("an alias with ::", "using IO = System.IO;\n", "", "return IO::File.Exists(\"a\") ? 1 : n;"),
        ("global", "global using System.IO;\n", OLD, "return File.Exists(\"a\") ? 1 : n;"),
        ("a comment behind", "using System.IO; // files\n", OLD, "return File.Exists(\"a\") ? 1 : n;"),
    ] {
        // A `global using` comes first.
        let global = lost.starts_with("global");
        let new = format!("        {new}\n");
        let texts = removed(lost, old, &new).map(|t| match global {
            true if t.contains(lost) => format!("{lost}{}", t.replacen(lost, "", 1)),
            _ => t,
        });
        conflicts(name, strs(&texts));
    }
}

/// A method that uses what only another project knows.
const VENDOR: &str = "    void Old(Shop s)\n    {\n        s.Order(Cart.Empty);\n    }\n\n";

#[test]
fn a_name_that_went_away_with_an_unknown_namespace_conflicts() {
    for (name, new) in [
        ("its type", "return Cart.Full.Length;"),
        ("its type again", "Shop s = null; return n;"),
        ("its call", "n.Order(n); return n;"),
    ] {
        let new = format!("        {new}\n");
        conflicts(name, strs(&removed("using Vendor;\n", VENDOR, &new)));
    }
    // Nothing says where a name comes from that no version had before.
    let new = "        return Brand.New(n).Thing();\n";
    clean("new", strs(&removed("using Vendor;\n", VENDOR, new)));
}

#[test]
fn a_type_of_system_is_only_known_with_its_using() {
    let old = "    void Old()\n    {\n        Console.Beep();\n    }\n\n";
    let new = "        Console.WriteLine(n);\n        return n;\n";
    let texts = removed("using Colorful;\n", old, new);
    clean("System.Console", strs(&texts));
    let texts = texts.map(|t| t.replace("using System;\n", ""));
    conflicts("Colorful.Console", strs(&texts));
}

#[test]
fn a_using_the_project_has_for_every_file_stays_clean() {
    // `Path` needs System.IO on the side without the `using` too.
    let base = BASE.replace("p.Trim()", "Path.GetFileName(p)");
    let ours = base.replace("using System.IO;\n", "").replace(OLD, "");
    let theirs = base.replace(LAST, "        return File.Exists(\"a\") ? 1 : n;\n");
    clean("implicit", [&base, &ours, &theirs]);
}

#[test]
fn an_attribute_conflicts() {
    let old = "    [FactAttribute]\n    void Old() { }\n\n";
    let base = base("using Xunit;\n", old);
    let ours = base.replace("using Xunit;\n", "").replace(old, "");
    let theirs = base.replace("    int Last", "    [Fact]\n    int Last");
    conflicts("[Fact]", [&base, &ours, &theirs]);
}

#[test]
fn a_property_elsewhere_does_not_hide_a_type() {
    let base = format!("{BASE}\nclass Item\n{{\n    public string Path;\n}}\n");
    let ours = base.replace("using System.IO;\n", "").replace(OLD, "");
    let theirs = base.replace(LAST, "        return Path.Combine(\"a\").Length;\n");
    conflicts("Item.Path", [&base, &ours, &theirs]);
}

#[test]
fn a_type_with_other_type_arguments_is_another_type() {
    let lost = "using System.Collections.Generic;\n";
    let base = base(lost, "").replace("p.Trim()", "((IEnumerable)p).X");
    let ours = base.replace(lost, "");
    let theirs = base.replace(LAST, "        IEnumerable<int> e = null;\n        return n;\n");
    conflicts("IEnumerable<int>", [&base, &ours, &theirs]);
}

#[test]
fn every_using_of_a_file_can_conflict() {
    // The only one, behind a comment; and several in a row.
    for lost in [
        "// License\n\nusing System.IO;\n",
        "using System.IO;\nusing System.Text;\n",
        "#if NET\nusing System.IO;\n#endif\n",
    ] {
        let base = BASE
            .replace("using System;\n", "")
            .replace("using System.Net;\n", "")
            .replace("using System.IO;\n", lost);
        let kept: String = lost
            .lines()
            .filter(|l| !l.starts_with("using"))
            .map(|l| format!("{l}\n"))
            .collect();
        let ours = base.replace(lost, &kept).replace(OLD, "");
        let theirs = base.replace(LAST, "        return File.Exists(\"a\") ? 1 : n;\n");
        conflicts(lost, [&base, &ours, &theirs]);
    }
    // Inside a namespace.
    let nested = |t: &str| {
        t.replace("using System.IO;\n", "")
            .replace("namespace App;\n", "namespace App;\n\nusing System.IO;\n")
    };
    let base = nested(BASE);
    let ours = base.replace("using System.IO;\n\n", "").replace(OLD, "");
    let theirs = base.replace(LAST, "        return File.Exists(\"a\") ? 1 : n;\n");
    conflicts("in a namespace", [&base, &ours, &theirs]);
}

#[test]
fn code_that_does_not_need_the_using_stays_clean() {
    let io = "using System.IO;\n";
    for (name, lost, old, new) in [
        ("no name", io, OLD, "return n + 1;"),
        ("names of the file", io, OLD, "return Keep(\"a\") + this.Keep(\"b\");"),
        ("a local", io, OLD, "var File = \"a\"; return File.Length;"),
        ("a name the other side uses", io, OLD, "return Helper.Other(n);"),
        ("a call the other side makes", io, OLD, "return \"a\".Trim().Length;"),
        ("a type of System", io, OLD, "Console.WriteLine(n); return Math.Max(n, 1);"),
        ("a static call", io, OLD, "return int.Parse(\"1\");"),
        ("a method of object", io, OLD, "return n.ToString().Length;"),
        ("a full name", io, OLD, "System.IO.FileInfo f = null; return n;"),
        ("named arguments and members", io, OLD, "return Helper.Size(new Helper { Dir = 1 }, File: 2);"),
        ("a comment and a string", io, OLD, "return n; // File.Exists(\"File\")"),
        ("an alias nobody uses", "using F = System.IO.File;\n", "", "return File.Exists(\"a\") ? 1 : n;"),
        ("the namespace around", "using App;\n", "", "return Other.F(n);"),
    ] {
        clean(name, strs(&removed(lost, old, &format!("        {new}\n"))));
    }
}

#[test]
fn a_using_that_is_still_there_in_another_form_stays_clean() {
    let theirs = BASE.replace(LAST, "        return File.Exists(\"a\") ? 1 : n;\n");
    let global = format!(
        "global using System.IO;\n{}",
        BASE.replace("using System.IO;\n", "")
    );
    clean("made global", [BASE, &global, &theirs]);
    // Used on the side without it: the name comes from another file.
    let ours = BASE.replace("using System.IO;\n", "");
    clean("still used", [BASE, &ours, &theirs]);
    // Both sides removed it.
    let theirs = theirs.replace("using System.IO;\n", "");
    let ours = ours.replace(OLD, "");
    clean("both removed it", [BASE, &ours, &theirs]);
}

/// Whatever the side without the `using` keeps of the file, taking its side of
/// the conflict or the other gives the two texts the merge could have been.
#[test]
fn each_side_of_the_conflict_is_a_whole_file() {
    let new = "        return File.Exists(\"a\") ? 1 : n;\n";
    let texts = removed("using System.IO;\n", OLD, new);
    let got = report(strs(&texts), DiffAlgorithm::Histogram).outcome;
    let MergeOutcome::Conflict { merged, .. } = got else {
        panic!("clean");
    };
    let without: String = merged
        .replace("<<<<<<< ours\n=======\nusing System.IO;\n>>>>>>> theirs\n", "");
    assert_eq!(without, texts[1].replace(LAST, new));
    let with = merged
        .replace("<<<<<<< ours\n=======\n", "")
        .replace(">>>>>>> theirs\n", "");
    assert_eq!(with, texts[2].replace(OLD, ""));
}
