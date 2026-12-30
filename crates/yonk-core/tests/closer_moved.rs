//! One side moves a block's closer past a definition: it unwraps a test in the
//! block and drops the block's own closer, or takes a test out of the block.
//! The code stays where that side has it, whatever the other side edits
//! elsewhere (fixture `js_moved_statements`, from express `test/json.js`).
use yonk_core::{merge::merge_files_report, MergeOptions, MergeOutcome};

/// `Ok` with the clean text, `Err` with the conflicted one.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Result<String, String> {
    let r = merge_files_report(path.as_ref(), base, ours, theirs, &MergeOptions::default()).unwrap();
    match r.outcome {
        MergeOutcome::Clean(text) => Ok(text),
        MergeOutcome::Conflict { merged, .. } => Err(merged),
    }
}

/// `text` with `from`, which it must hold exactly once, replaced by `to`.
fn sub(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in:\n{text}");
    text.replacen(from, to, 1)
}

const JS: &str = "\
describe('app', function () {
  describe('limit', function () {
    it('one', function (done) {
      first(1, done)
    })

    it('two', function (done) {
      var server = createApp({ limit: '1kb' })
      second(server, done)
    })

    it('three', function (done) {
      third(3, done)
    })
  })

  describe('far', function () {
    it('away', function (done) {
      far(1, done)
    })
  })
})
";

const TS_CLASS: &str = "\
describe('app', () => {
  class Limit {
    one() {
      return first(1);
    }
  }

  describe('limit', () => {
    it('two', () => {
      second(2);
    });

    it('three', () => {
      third(3);
    });
  });

  it('away', () => {
    far(1);
  });
});
";

/// The mover's edits, as (from, to) pairs.
type Edits<'a> = &'a [(&'a str, &'a str)];

/// The other side edits `far(1`, away from the moved closer: the result is the
/// mover's text with that edit, as git has it, in both side orders.
#[test]
fn the_code_stays_where_the_mover_has_it() {
    let cases: &[(&str, &str, &str, Edits)] = &[
        (
            "the second test unwrapped, the block's closer dropped",
            "test/json.js",
            JS,
            &[
                ("    it('two', function (done) {\n", ""),
                ("(3, done)\n    })\n  })\n", "(3, done)\n    })\n"),
            ],
        ),
        (
            "the first test unwrapped",
            "test/json.js",
            JS,
            &[
                ("    it('one', function (done) {\n", ""),
                ("(3, done)\n    })\n  })\n", "(3, done)\n    })\n"),
            ],
        ),
        (
            "the last test moved out of the block",
            "test/json.js",
            JS,
            &[
                (
                    "\n    it('three', function (done) {\n      third(3, done)\n    })\n  })\n",
                    "  })\n\n  it('three', function (done) {\n    third(3, done)\n  })\n",
                ),
            ],
        ),
        (
            "the next test moved into the block",
            "test/limit.test.ts",
            TS_CLASS,
            &[
                ("      third(3);\n    });\n  });\n", "      third(3);\n    });\n"),
                ("    far(1);\n  });\n", "    far(1);\n  });\n  });\n"),
            ],
        ),
    ];
    for (name, path, base, edits) in cases {
        let mover = edits
            .iter()
            .fold(base.to_string(), |text, (from, to)| sub(&text, from, to));
        let other = sub(base, "far(1", "far(9");
        let want = sub(&mover, "far(1", "far(9");
        for (order, ours, theirs) in [("ours", &mover, &other), ("theirs", &other, &mover)] {
            let got = merge(path, base, ours, theirs);
            assert_eq!(got.as_ref(), Ok(&want), "{name}, moved by {order}");
        }
    }
}

/// One side unwraps the last test of a block, the other adds one after it: the
/// added test must not land above the statements that lost their test.
#[test]
fn a_test_added_after_an_unwrapped_one_stays_after_it() {
    let last = "      third(3, done)\n    })\n";
    let added = "\n    it('new', function (done) {\n      fresh(4, done)\n    })\n";
    let mover = sub(JS, "    it('three', function (done) {\n", "");
    let mover = sub(&mover, "third(3, done)\n    })\n  })\n", "third(3, done)\n    })\n");
    let other = sub(JS, last, &format!("{last}{added}"));
    for (ours, theirs) in [(&mover, &other), (&other, &mover)] {
        if let Ok(got) = merge("test/json.js", JS, ours, theirs) {
            let at = |s: &str| got.find(s).unwrap();
            assert!(at("third(3") < at("fresh(4"), "{got}");
        }
    }
}

/// Both sides move a closer, each in its own block: neither layout holds both
/// moves, so the result is git's text or a conflict.
#[test]
fn both_sides_move_a_closer() {
    let last = "\n    it('three', function (done) {\n      third(3, done)\n    })\n  })\n";
    let out = "  })\n\n  it('three', function (done) {\n    third(3, done)\n  })\n";
    let base = sub(
        JS,
        "      far(1, done)\n    })\n",
        "      far(1, done)\n    })\n\n    it('last', function (done) {\n      last(1, done)\n    })\n",
    );
    let far = "\n    it('last', function (done) {\n      last(1, done)\n    })\n  })\n";
    let far_out = "  })\n\n  it('last', function (done) {\n    last(1, done)\n  })\n";
    let a = sub(&base, last, out);
    let b = sub(&base, far, far_out);
    let want = sub(&a, far, far_out);
    for (ours, theirs) in [(&a, &b), (&b, &a)] {
        if let Ok(got) = merge("test/json.js", &base, ours, theirs) {
            assert_eq!(got, want);
        }
    }
}

/// The real file, in both side orders (the fixture corpus runs one).
#[test]
fn express_json_test_in_both_side_orders() {
    // Prefer the value `cargo test` sets (see `test_support::manifest_dir`).
    let root = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets it");
    let dir = std::path::Path::new(&root).join("../../tests/fixtures/js_moved_statements");
    let read = |name: &str| std::fs::read_to_string(dir.join(format!("{name}.js"))).unwrap();
    let [base, ours, theirs, want] = ["base", "ours", "theirs", "expected"].map(read);
    for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge("test/json.js", &base, a, b).as_ref(), Ok(&want));
    }
}
