//! Shapes of Go edits that git merges clean and right, where Yonk once left a
//! conflict, each beside a near one that must stay a conflict. Every case runs
//! with the sides both ways round.
use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

fn git(b: &str, o: &str, t: &str) -> String {
    let m = line::merge_lines(b, o, t, &line::Labels::default());
    assert!(m.is_clean(), "git conflicts too:\n{}", m.text);
    m.text
}

/// Yonk gives git's text, which holds each of `parts` once.
#[track_caller]
fn assert_git_text(b: &str, o: &str, t: &str, parts: &[&str]) {
    for (o, t) in [(o, t), (t, o)] {
        let want = git(b, o, t);
        for part in parts {
            assert_eq!(want.matches(part).count(), 1, "{part:?} in\n{want}");
        }
        let got = merge_files(Path::new("a.go"), b, o, t, &MergeOptions::default()).unwrap();
        assert_eq!(got, MergeOutcome::Clean(want));
    }
}

/// Git merges clean, and Yonk refuses it.
#[track_caller]
fn assert_refused(b: &str, o: &str, t: &str) {
    for (o, t) in [(o, t), (t, o)] {
        let text = git(b, o, t);
        let got = merge_files(Path::new("a.go"), b, o, t, &MergeOptions::default()).unwrap();
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "merged clean, git's text:\n{text}"
        );
    }
}

/// `text` with `from`, which it holds once, replaced.
#[track_caller]
fn put(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} in\n{text}");
    text.replace(from, to)
}

const REPORT: &str = r#"package shop

func report(kind string, orders []Order) int {
	total := 0
	switch kind {
	case "paid":
		for _, o := range orders {
			check(o)
			total += o.Paid
		}
		log(total)
	case "open":
		first := orders[0]
		name := first.Name
		warn(name)
		for _, o := range orders {
			check(o)
			total += o.Open
			visit(o.Customer)
		}
		log(total)
	}
	return total
}

func last() int {
	return 1
}
"#;

const OPEN_LOOP: &str = r#"		for _, o := range orders {
			check(o)
			total += o.Open
			visit(o.Customer)
		}
		log(total)
"#;

/// The open orders' loop in a function of its own, which checks each twice.
fn extracted(text: &str) -> String {
    let text = put(text, OPEN_LOOP, "		total = openTotal(orders)\n");
    put(
        &text,
        "func last() int {",
        r#"func openTotal(orders []Order) int {
	total := 0
	for _, o := range orders {
		check(o)
		total += o.Open
		visit(o.Customer)
		check(o)
	}
	log(total)
	return total
}

func last() int {"#,
    )
}

#[test]
fn both_sides_move_the_same_code_out_and_one_edits_the_rest() {
    let moved = extracted(REPORT);
    let edited = put(
        &moved,
        "		first := orders[0]\n		name := first.Name\n",
        "		name := orders[0].Name\n",
    );
    let other = put(&moved, "	return 1\n", "	return 2\n");
    let other = put(&other, "	switch kind {\n", "	switch trim(kind) {\n");
    assert_git_text(
        REPORT,
        &edited,
        &other,
        &[
            "func openTotal(",
            "name := orders[0].Name",
            "switch trim(kind)",
        ],
    );
}

#[test]
fn an_edit_to_a_line_that_both_moved_and_left_behind_conflicts() {
    // As above, but the old place still logs, as the new function does: the
    // other side's own edit to a log line reaches only one of them.
    let call = "		total = openTotal(orders)\n";
    let moved = put(&extracted(REPORT), call, &format!("{call}		log(total)\n"));
    let edited = put(
        &moved,
        "		log(total)\n	case \"open\":\n",
        "		log(kind, total)\n	case \"open\":\n",
    );
    let other = put(
        &moved,
        "		first := orders[0]\n		name := first.Name\n",
        "		name := orders[0].Name\n",
    );
    assert_refused(REPORT, &other, &edited);
}

const SERVER_TEST: &str = r#"package web

func TestHealth(t *testing.T) {
	go serve(port)

	// The server needs a moment before it answers.
	pause(5 * second)

	url := "http://localhost" + port

	res := get(t, url+"/health")
	equal(t, 200, res.Code)
	discard(t, res)

	res = get(t, url+"/ready")
	equal(t, 503, res.Code)
	discard(t, res)
}
"#;

/// `SERVER_TEST` waiting in a new helper with this loop body.
fn waiting(body: &str) -> String {
    let text = put(
        SERVER_TEST,
        "	// The server needs a moment before it answers.\n	pause(5 * second)\n\n",
        "",
    );
    let text = put(&text, "+ port\n", "+ port\n\n	await(t, url)\n");
    format!(
        "{text}\n// The server needs a moment before it answers.\nfunc await(t *testing.T, url string) {{\n\tfor range 50 {{\n{body}\t}}\n\tt.Fatal(\"not ready\")\n}}\n"
    )
}

#[test]
fn a_helper_that_only_took_a_comment_holds_no_copy() {
    let checks = put(
        SERVER_TEST,
        "	equal(t, 503, res.Code)\n",
        "	equal(t, 503, res.Code)\n	equal(t, \"no\", res.Stopping)\n",
    );
    let helper = waiting("		res, err := try(url)\n		if res != nil {\n			discard(t, res)\n		}\n		if err == nil {\n			return\n		}\n");
    assert_git_text(
        SERVER_TEST,
        &checks,
        &helper,
        &["	await(t, url)\n", "res.Stopping", "func await("],
    );
}

#[test]
fn a_helper_with_a_copy_of_the_edited_lines_conflicts() {
    let checks = put(
        SERVER_TEST,
        "	equal(t, 503, res.Code)\n",
        "	equal(t, 503, res.Code)\n	equal(t, \"no\", res.Stopping)\n",
    );
    let helper =
        waiting("		res := get(t, url+\"/ready\")\n		equal(t, 503, res.Code)\n		discard(t, res)\n");
    assert_refused(SERVER_TEST, &checks, &helper);
}

const FLAGS: &str = r#"package conf

func flags(fs *Set, c *Config) {
	// limits
	fs.Int(&c.Rate, "rate", "Requests a second.")
	fs.Int(&c.Burst, "burst", "Requests at once.")

	// names
	fs.Text(&c.Name, "name", "Name of the server.")
}
"#;

#[test]
fn a_new_paragraph_below_a_line_added_to_the_one_above() {
    let line = put(
        FLAGS,
        "at once.\")\n",
        "at once.\")\n	fs.Bool(&c.Reuse, \"reuse\", \"Share the port.\")\n",
    );
    let paragraph = put(
        FLAGS,
        "	// names\n",
        "	// waiting\n	fs.Int(&peer.Read, \"read\", \"Seconds to read.\")\n\n	// names\n",
    );
    assert_git_text(
        FLAGS,
        &line,
        &paragraph,
        &["at once.\")\n	fs.Bool(", "port.\")\n\n	// waiting\n"],
    );
}

#[test]
fn a_new_paragraph_that_sets_what_the_line_above_reads_conflicts() {
    let line = put(
        FLAGS,
        "at once.\")\n",
        "at once.\")\n	fs.Bool(&c.Reuse, prefix+\"reuse\", \"Share the port.\")\n",
    );
    let paragraph = put(
        FLAGS,
        "	// names\n",
        "	// the peers' own\n	prefix = \"peer-\"\n\n	// names\n",
    );
    assert_refused(FLAGS, &line, &paragraph);
}

const LISTEN: &str = r#"package embed

func start(c *Config) error {
	return openPorts(c)
}

func openPorts(c *Config) error {
	if c.Empty() {
		warnf("no address")
	}
	for _, u := range c.Addresses {
		proto := "tcp"
		if u.Local {
			proto = "unix"
		}
		l, err := listen(proto, u.Host)
		if err != nil {
			return err
		}
		if limit() < least {
			warnf("few descriptors")
		}
		c.open = append(c.open, l)
	}
	return nil
}
"#;

/// `LISTEN` with the function renamed and its warnings wrapped.
fn renamed() -> String {
    let wrap = |pad: &str, text: &str| {
        format!(
            "{pad}if c.log != nil {{\n{pad}\tc.log.Warn(\n{pad}\t\t\"{text}\",\n{pad}\t\tfield(\"name\", c.Name),\n{pad}\t\tfield(\"limit\", limit()),\n{pad}\t\tfield(\"least\", least),\n{pad}\t)\n{pad}}} else {{\n{pad}\twarnf(\"{text}\")\n{pad}}}\n"
        )
    };
    let text = LISTEN.replace("openPorts", "configurePorts");
    let text = put(
        &text,
        "		warnf(\"no address\")\n",
        &wrap("\t\t", "no address"),
    );
    put(
        &text,
        "			warnf(\"few descriptors\")\n",
        &wrap("\t\t\t", "few descriptors"),
    )
}

/// `LISTEN` with `proto` under a new name.
fn network() -> String {
    LISTEN.replace("proto", "network")
}

#[test]
fn an_edit_to_a_function_the_other_side_renamed_and_rewrote() {
    assert_git_text(
        LISTEN,
        &renamed(),
        &network(),
        &[
            "func configurePorts(",
            "listen(network, u.Host)",
            "Warn(\n\t\t\t\t\"no address\"",
        ],
    );
}

#[test]
fn an_edit_to_a_deleted_function_beside_a_look_alike_conflicts() {
    // Base holds a near copy: the new function may be that one's.
    let twin = LISTEN[LISTEN.find("func openPorts").unwrap()..]
        .replace("openPorts", "openPeers")
        .replace("Addresses", "Peers");
    let [b, o, t] = [LISTEN.to_owned(), renamed(), network()].map(|s| format!("{s}\n{twin}"));
    assert_refused(&b, &o, &t);
}
