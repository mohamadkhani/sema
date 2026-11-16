use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn codec(args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_codec"))
        .args(args)
        .current_dir(ROOT)
        .output()
        .expect("failed to run codec");
    Run {
        code: out.status.code().expect("killed by signal"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// First line of `show` output, which always carries the handle and hash.
fn first_header(stdout: &str) -> &str {
    stdout.lines().next().expect("header line")
}

/// The `@start-end` field of a header.
fn header_range(header: &str) -> &str {
    header
        .split_once(" @")
        .and_then(|(_, rest)| rest.split_once(' '))
        .map(|(range, _)| range)
        .expect("range field")
}

/// The `#hash` field of a header.
fn header_hash(header: &str) -> &str {
    header.rsplit_once(" #").expect("hash suffix").1
}

#[test]
fn langs_lists_supported_languages() {
    let run = codec(&["langs"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("java:java"), "{}", run.stdout);
    assert!(run.stdout.contains("rust:rs"), "{}", run.stdout);
}

#[test]
fn outline_java_lists_members_without_bodies() {
    let run = codec(&["outline", "fixtures/Foo.java"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("  method total(List<Integer> items):int:14-20"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("  field count: int:7"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("    method touch():void"),
        "{}",
        run.stdout
    );
    // The outline is a skeleton: no statement bodies leak into it.
    assert!(!run.stdout.contains("sum += x"));
}

#[test]
fn outline_rust_separates_trait_and_inherent_impls() {
    let run = codec(&["outline", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("impl Point:"), "{}", run.stdout);
    assert!(
        run.stdout.contains("impl fmt::Display for Point:"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("fn fmt(&self, f: &mut fmt::Formatter<'_>)"),
        "{}",
        run.stdout
    );
}

#[test]
fn outline_respects_depth() {
    let run = codec(&["outline", "fixtures/Foo.java", "--depth", "0"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("class Foo:"), "{}", run.stdout);
    assert!(!run.stdout.contains("method total"), "{}", run.stdout);
}

#[test]
fn outline_filters_by_kind() {
    let run = codec(&["outline", "fixtures/Foo.java", "--kind", "method"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("method total"), "{}", run.stdout);
    assert!(!run.stdout.contains("field count"), "{}", run.stdout);
}

#[test]
fn show_prints_the_exact_node() {
    let run = codec(&["show", "fixtures/Foo.java::Foo.total:14"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures/Foo.java::Foo.total:14-20 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("sum += x;"), "{}", run.stdout);
}

#[test]
fn show_sig_drops_the_body() {
    let run = codec(&["show", "fixtures/point.rs::Point.total", "--sig"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("pub fn total(xs: &[i32]) -> i32 {"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("let mut sum"), "{}", run.stdout);
}

#[test]
fn show_resolves_by_unique_suffix() {
    let run = codec(&["show", "--in", "fixtures/point.rs", "origin"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/point.rs::Point.origin"),
        "{}",
        run.stdout
    );
}

#[test]
fn show_header_carries_a_stable_symbol_hash() {
    let first = codec(&["show", "fixtures/point.rs::Point.origin"]);
    let second = codec(&["show", "fixtures/point.rs::Point.origin"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert_eq!(first.stdout, second.stdout);

    let header = first_header(&first.stdout);
    let (head, hash) = header.rsplit_once(" #").expect("hash suffix");
    assert_eq!(head, "fixtures/point.rs::Point.origin:11-13 @115-178");
    assert_eq!(hash.len(), 8, "{header:?}");
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()), "{header:?}");
}

#[test]
fn show_sig_keeps_the_full_declaration_hash() {
    let full = codec(&["show", "fixtures/point.rs::Point.total"]);
    let sig = codec(&["show", "fixtures/point.rs::Point.total", "--sig"]);
    assert_eq!(full.code, 0, "{}", full.stderr);
    assert_eq!(sig.code, 0, "{}", sig.stderr);

    let full_header = first_header(&full.stdout);
    let sig_header = first_header(&sig.stdout);
    // The printed slices differ, so a hash taken from the slice would differ.
    assert_ne!(header_range(full_header), header_range(sig_header));
    assert_eq!(
        header_hash(full_header),
        header_hash(sig_header),
        "{full_header:?} vs {sig_header:?}"
    );
    assert_eq!(header_hash(full_header).len(), 8, "{full_header:?}");
}

#[test]
fn show_hash_changes_when_the_declaration_changes() {
    let source =
        std::fs::read_to_string(format!("{ROOT}/fixtures/point.rs")).expect("read fixture");
    let file = std::env::temp_dir().join(format!(
        "codec-show-hash-{}-{}.rs",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::write(&file, &source).expect("write temp copy");
    let path = file.to_str().expect("utf-8 path").to_string();

    let before = codec(&["show", &format!("{path}::Point.origin")]);

    // A harmless comment inside the body is enough to re-identify the target.
    let edited = source.replacen(
        "        Self { x: 0.0, y: 0.0 }\n",
        "        Self { x: 0.0, y: 0.0 }\n        // harmless\n",
        1,
    );
    assert_ne!(edited, source, "fixture body changed shape");
    std::fs::write(&file, &edited).expect("write edited copy");

    let after = codec(&["show", &format!("{path}::Point.origin")]);
    std::fs::remove_file(&file).expect("cleanup");

    assert_eq!(before.code, 0, "{}", before.stderr);
    assert_eq!(after.code, 0, "{}", after.stderr);

    let before_hash = header_hash(first_header(&before.stdout));
    let after_hash = header_hash(first_header(&after.stdout));
    assert_ne!(before_hash, after_hash, "{:?}", before.stdout);
    assert_eq!(after_hash.len(), 8, "{:?}", after.stdout);
    assert!(
        after_hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "{:?}",
        after.stdout
    );
}

#[test]
fn show_reports_ambiguity_with_candidates() {
    let run = codec(&["show", "fixtures/Foo.java::Foo.total"]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.is_empty());
    assert!(run.stderr.contains("ambiguous"), "{}", run.stderr);
    assert!(
        run.stderr
            .contains("total(List<Integer> items, int offset):int"),
        "{}",
        run.stderr
    );
}

#[test]
fn show_missing_symbol_exits_one() {
    let run = codec(&["show", "fixtures/Foo.java::Foo.nope"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("symbol not found"), "{}", run.stderr);
    assert!(run.stderr.contains("Foo.total"), "{}", run.stderr);
}

#[test]
fn unsupported_extension_exits_two() {
    let run = codec(&["outline", "Cargo.toml"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("unsupported file type"),
        "{}",
        run.stderr
    );
}

#[test]
fn broken_syntax_still_outlines_but_marks_errors() {
    let run = codec(&["outline", "fixtures/broken.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("fn good"), "{}", run.stdout);
    assert!(run.stdout.contains("!errors:"), "{}", run.stdout);
}

#[test]
fn broken_syntax_degrades_show_to_exit_three() {
    let run = codec(&["show", "fixtures/broken.rs::nothing"]);
    assert_eq!(run.code, 3);
    assert!(run.stderr.contains("syntax error"), "{}", run.stderr);
}

#[test]
fn tree_summarizes_a_directory() {
    let run = codec(&["tree", "fixtures"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures @ 3 files, 8 decls, 2 errors"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("Foo.java (1 decl)"), "{}", run.stdout);
    assert!(
        run.stdout.contains("broken.rs (1 decl, !2)"),
        "{}",
        run.stdout
    );
    // Depth 1 shows containers only, not their members.
    assert!(run.stdout.contains("class Foo:6-31"), "{}", run.stdout);
    assert!(!run.stdout.contains("method total"), "{}", run.stdout);
}

#[test]
fn tree_depth_zero_lists_files_only() {
    let run = codec(&["tree", "fixtures", "--depth", "0"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("Foo.java (0 decls)"), "{}", run.stdout);
    assert!(!run.stdout.contains("class Foo"), "{}", run.stdout);
}

#[test]
fn tree_depth_two_nests_members() {
    let run = codec(&["tree", "fixtures", "--depth", "2"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("      field count: int:7"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("      method total(List<Integer> items):int"),
        "{}",
        run.stdout
    );
}

#[test]
fn tree_filters_by_kind() {
    let run = codec(&["tree", "fixtures", "--kind", "fn"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("fn good"), "{}", run.stdout);
    assert!(!run.stdout.contains("class Foo"), "{}", run.stdout);
}

#[test]
fn tree_respects_gitignore() {
    let run = codec(&["tree", "."]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("src/"), "{}", run.stdout);
    assert!(!run.stdout.contains("target/"), "{}", run.stdout);
}

#[test]
fn tree_on_a_single_file_works() {
    let run = codec(&["tree", "fixtures/Foo.java", "--depth", "2"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/Foo.java @ 1 file, 8 decls"),
        "{}",
        run.stdout
    );
}

#[test]
fn tree_missing_path_exits_one() {
    let run = codec(&["tree", "no/such/dir"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("no such path"), "{}", run.stderr);
}

#[test]
fn find_rust_pattern_reports_symbol_and_range() {
    let run = codec(&["find", "sum += $X", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "fixtures/point.rs::Point.total:18 @277-285\n  sum += x\n"
    );
    assert!(!run.stdout.contains('\u{1b}'), "agent output must be plain");
}

#[test]
fn find_java_pattern_reports_member_symbol() {
    let run = codec(&["find", "total($A)", "--in", "fixtures/Foo.java"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "fixtures/Foo.java::Foo.total:23 @449-461\n  total(items)\n"
    );
}

#[test]
fn find_without_enclosing_declaration_prints_dash() {
    let run = codec(&["find", "use $A;", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "fixtures/point.rs::-:1 @0-13\n  use std::fmt;\n"
    );
}

#[test]
fn find_multiline_snippet_keeps_indentation() {
    let run = codec(&[
        "find",
        "pub fn origin() -> Self { $$$B }",
        "--in",
        "fixtures/point.rs",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "fixtures/point.rs::Point.origin:11 @115-178\n  pub fn origin() -> Self {\n          Self { x: 0.0, y: 0.0 }\n      }\n"
    );
}

#[test]
fn find_attributes_multi_declarator_field_to_the_right_name() {
    let name = codec(&["find", "name", "--in", "fixtures/Foo.java"]);
    assert_eq!(name.code, 0, "{}", name.stderr);
    assert_eq!(
        name.stdout,
        "fixtures/Foo.java::Foo.name:8 @147-151\n  name\n"
    );

    let label = codec(&["find", "label", "--in", "fixtures/Foo.java"]);
    assert_eq!(label.code, 0, "{}", label.stderr);
    assert_eq!(
        label.stdout,
        "fixtures/Foo.java::Foo.label:8 @153-158\n  label\n"
    );
}

#[test]
fn find_empty_pattern_exits_two() {
    let run = codec(&["find", "", "--in", "fixtures"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("pattern"), "{}", run.stderr);
}

#[test]
fn find_pattern_bad_for_one_language_exits_two_naming_language() {
    let run = codec(&["find", "sum += 1; sum += 2;", "--in", "fixtures"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("pattern"), "{}", run.stderr);
    assert!(run.stderr.contains("java"), "{}", run.stderr);
    assert!(run.stderr.contains("--lang rust"), "{}", run.stderr);
}

#[test]
fn find_invalid_syntax_pattern_exits_two() {
    let run = codec(&["find", "fn (", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("pattern"), "{}", run.stderr);
}

#[test]
fn find_pattern_with_nested_syntax_error_exits_two() {
    // The root parses as a `let` statement; only the missing initializer is
    // an ERROR node, so a root-only check would accept this pattern.
    let run = codec(&["find", "let $A = ;", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("syntax errors"), "{}", run.stderr);
}

#[test]
fn find_rejects_deeply_nested_pattern_without_crashing() {
    let nested = format!("{}x{}", "(".repeat(600), ")".repeat(600));
    let run = codec(&["find", &nested, "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("nests deeper"), "{}", run.stderr);
}

#[test]
fn find_is_deterministic() {
    let first = codec(&["find", "sum += $X", "--in", "fixtures"]);
    let second = codec(&["find", "sum += $X", "--in", "fixtures"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert_eq!(first.stdout, second.stdout);
    let java = first.stdout.find("Foo.java").expect("java match");
    let rust = first.stdout.find("point.rs").expect("rust match");
    assert!(java < rust, "{}", first.stdout);
}

#[test]
fn find_limit_truncates_and_marks() {
    let all = codec(&["find", "$A", "--in", "fixtures"]);
    assert_eq!(all.code, 0, "{}", all.stderr);
    let total = all
        .stdout
        .lines()
        .filter(|line| line.starts_with("fixtures/"))
        .count();
    assert!(total > 1, "{}", all.stdout);

    let run = codec(&["find", "$A", "--in", "fixtures", "--limit", "1"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let headers = run
        .stdout
        .lines()
        .filter(|line| line.starts_with("fixtures/"))
        .count();
    assert_eq!(headers, 1, "{}", run.stdout);
    let lines: Vec<&str> = run.stdout.lines().collect();
    let truncated = lines[lines.len() - 2];
    assert_eq!(
        truncated,
        format!("!truncated: 1 of {total} matches; raise --limit for the rest")
    );
    assert_eq!(
        lines[lines.len() - 1],
        "!errors: 1 file(s) with syntax errors; matches there may be incomplete"
    );
}

#[test]
fn find_lang_filter_excludes_other_languages() {
    let run = codec(&["find", "sum += $X", "--in", "fixtures", "--lang", "java"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "fixtures/Foo.java::Foo.total:17 @331-339\n  sum += x\n"
    );
}

#[test]
fn find_no_matches_is_silent_on_a_clean_tree() {
    let clean = codec(&["find", "zzz($A)", "--in", "fixtures/point.rs"]);
    assert_eq!(clean.code, 0, "{}", clean.stderr);
    assert!(clean.stdout.is_empty(), "{}", clean.stdout);
}

#[test]
fn find_no_matches_still_reports_syntax_errors() {
    // A missed match may be caused by an unparsed file, so an empty result
    // over a dirty tree carries the warning instead of looking authoritative.
    let dirty = codec(&["find", "zzz($A)", "--in", "fixtures"]);
    assert_eq!(dirty.code, 0, "{}", dirty.stderr);
    assert_eq!(
        dirty.stdout,
        "!errors: 1 file(s) with syntax errors; matches there may be incomplete\n"
    );
}

#[test]
fn find_header_can_be_passed_to_show() {
    let found = codec(&["find", "sum += $X", "--in", "fixtures/Foo.java"]);
    assert_eq!(found.code, 0, "{}", found.stderr);
    let header = found.stdout.lines().next().expect("one match");
    let target = header.split(" @").next().expect("range is separate");
    let shown = codec(&["show", target]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    assert!(shown.stdout.contains("sum += x;"), "{}", shown.stdout);
}

#[test]
fn find_rejects_unsupported_lang() {
    let run = codec(&["find", "$A", "--in", "fixtures", "--lang", "go"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("invalid value"), "{}", run.stderr);
}

#[test]
fn find_rejects_zero_limit() {
    let run = codec(&["find", "$A", "--in", "fixtures", "--limit", "0"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("--limit"), "{}", run.stderr);
}

#[test]
fn find_pretty_appends_source_hash() {
    let run = codec(&["--pretty", "find", "use $A;", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let header = run.stdout.lines().next().unwrap_or_default();
    let (head, hash) = header.rsplit_once(" #").expect("hash suffix");
    assert_eq!(head, "fixtures/point.rs::-:1 @0-13");
    assert_eq!(hash.len(), 8, "{header:?}");
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()), "{header:?}");
}

#[test]
fn find_marks_files_with_syntax_errors() {
    let run = codec(&["find", "sum += $X", "--in", "fixtures"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let last = run.stdout.lines().last().unwrap_or_default();
    assert_eq!(
        last,
        "!errors: 1 file(s) with syntax errors; matches there may be incomplete"
    );
}

#[test]
fn find_missing_path_exits_one() {
    let run = codec(&["find", "$A", "--in", "no/such/dir"]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("no such path"), "{}", run.stderr);
}

#[test]
fn find_unsupported_file_exits_two() {
    let run = codec(&["find", "$A", "--in", "Cargo.toml"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(
        run.stderr.contains("unsupported file type"),
        "{}",
        run.stderr
    );
}

#[test]
fn find_rejects_lang_that_contradicts_the_file() {
    let run = codec(&[
        "find",
        "sum += $X",
        "--in",
        "fixtures/Foo.java",
        "--lang",
        "rust",
    ]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("is java, not rust"), "{}", run.stderr);
}

#[test]
fn find_reports_when_no_file_can_be_scanned() {
    let run = codec(&["find", "$A", "--in", "docs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "!files: 0 supported files under docs\n");
}

#[test]
fn find_reports_files_it_could_not_read() {
    let dir = std::env::temp_dir().join(format!(
        "codec-find-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(dir.join("ok.rs"), "fn ok() {}\n").expect("write");
    std::fs::write(dir.join("latin.rs"), [0xff, 0xfe]).expect("write");

    let run = codec(&[
        "find",
        "fn $F($$$A) { $$$B }",
        "--in",
        dir.to_str().expect("utf-8 path"),
    ]);

    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("::ok:1 @0-10"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!skipped: 1 file(s) could not be read"),
        "{}",
        run.stdout
    );
}
