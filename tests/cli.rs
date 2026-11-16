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
