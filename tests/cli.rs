use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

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

/// Same as `codec`, with a transaction piped to stdin.
fn codec_stdin(args: &[&str], yaml: &str) -> Run {
    codec_stdin_with(args, yaml, None)
}

/// Same as `codec_stdin`, with PATH replaced so formatter lookup can fail.
fn codec_stdin_with(args: &[&str], yaml: &str, path_var: Option<&str>) -> Run {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codec"));
    command
        .args(args)
        .current_dir(ROOT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = path_var {
        command.env("PATH", path);
    }
    let mut child = command.spawn().expect("failed to run codec");
    child
        .stdin
        .as_mut()
        .expect("stdin piped")
        .write_all(yaml.as_bytes())
        .expect("write transaction");
    let out = child.wait_with_output().expect("codec output");
    Run {
        code: out.status.code().expect("killed by signal"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Same as `codec_stdin`, with a chosen working directory.
fn codec_stdin_cwd(args: &[&str], yaml: &str, cwd: &Path) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codec"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run codec");
    child
        .stdin
        .as_mut()
        .expect("stdin piped")
        .write_all(yaml.as_bytes())
        .expect("write transaction");
    let out = child.wait_with_output().expect("codec output");
    Run {
        code: out.status.code().expect("killed by signal"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Same as `codec`, with a chosen working directory. `.codec.toml` discovery
/// starts at the current directory, so tests that use a config need this.
fn codec_in(args: &[&str], cwd: &Path) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_codec"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("failed to run codec");
    Run {
        code: out.status.code().expect("killed by signal"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// A unique directory under the system temp dir, removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "codec-apply-{tag}-{}-{nanos}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("temp dir");
        Self { path }
    }

    /// Copy a tracked fixture into the directory and return the copy's path.
    fn copy(&self, fixture: &str) -> PathBuf {
        let name = Path::new(fixture).file_name().expect("fixture file name");
        let target = self.path.join(name);
        std::fs::copy(Path::new(ROOT).join(fixture), &target).expect("copy fixture");
        target
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        self.write_bytes(name, content.as_bytes())
    }

    fn write_bytes(&self, name: &str, content: &[u8]) -> PathBuf {
        let target = self.path.join(name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("temp parent dir");
        }
        std::fs::write(&target, content).expect("write temp file");
        target
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read temp file")
}

/// Run git in a fixture repository with a hermetic identity and no global
/// config. Returns trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "codec test")
        .env("GIT_AUTHOR_EMAIL", "codec@example.com")
        .env("GIT_COMMITTER_NAME", "codec test")
        .env("GIT_COMMITTER_EMAIL", "codec@example.com")
        .output()
        .expect("failed to run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct RevisionFixture {
    dir: TempDir,
    first: String,
    second: String,
}

/// Two commits over `src/lib.rs` and `src/main.rs`. The working tree is reset
/// to the first commit; `second` is kept as a revision to inspect. `new_name`
/// exists only in the second commit.
fn revision_fixture(tag: &str) -> RevisionFixture {
    let dir = TempDir::new(tag);
    git(&dir.path, &["init", "--quiet"]);
    dir.write("src/lib.rs", "pub fn old_name() -> u32 {\n    1\n}\n");
    dir.write("src/main.rs", "fn main() {\n    old_name();\n}\n");
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "first"]);
    let first = git(&dir.path, &["rev-parse", "HEAD"]);

    dir.write(
        "src/lib.rs",
        "pub fn old_name() -> u32 {\n    1\n}\n\npub fn new_name() -> u32 {\n    old_name() + 1\n}\n",
    );
    dir.write("src/main.rs", "fn main() {\n    new_name();\n}\n");
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "second"]);
    let second = git(&dir.path, &["rev-parse", "HEAD"]);

    git(&dir.path, &["reset", "--hard", "--quiet", &first]);
    RevisionFixture { dir, first, second }
}

/// A temp project whose Rust check prints one generic diagnostic for
/// `src/a.rs`. The command runs from the project root, as configured checks do.
fn generic_check_project(tag: &str) -> TempDir {
    let dir = TempDir::new(tag);
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"echo 'src/a.rs:2:5: error: boom'\"\n",
    );
    dir.write("src/a.rs", "fn main() {}\n");
    dir
}

/// The declaration hash `show` prints, used to pin an `apply` target.
fn symbol_hash(path: &Path, symbol: &str) -> String {
    let run = codec(&["show", &format!("{}::{symbol}", path.display())]);
    assert_eq!(run.code, 0, "show failed: {}", run.stderr);
    header_hash(first_header(&run.stdout)).to_string()
}

/// The declaration body as `show` prints it: everything below the header,
/// ready to paste into a `replace` op.
fn shown_body(path: &Path, symbol: &str) -> String {
    let run = codec(&["show", &format!("{}::{symbol}", path.display())]);
    assert_eq!(run.code, 0, "show failed: {}", run.stderr);
    let body: Vec<&str> = run.stdout.lines().skip(1).collect();
    assert!(!body.is_empty(), "show printed no body");
    format!("{}\n", body.join("\n"))
}

/// One op in the envelope, with a `body` block scalar indented for YAML.
fn op_yaml(
    kind: &str,
    target: &Path,
    symbol: &str,
    hash: &str,
    body: Option<&str>,
    before: Option<&str>,
) -> String {
    let mut out = format!(
        "  - op: {kind}\n    target: \"{}::{symbol}\"\n    hash: \"{hash}\"\n",
        target.display()
    );
    if let Some(before) = before {
        out.push_str(&format!("    before: \"{before}\"\n"));
    }
    if let Some(body) = body {
        out.push_str("    body: |\n");
        for line in body.lines() {
            out.push_str(&format!("      {line}\n"));
        }
    }
    out
}

fn transaction(ops: &[String]) -> String {
    let mut out = String::from("ops:\n");
    for op in ops {
        out.push_str(op);
    }
    out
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
    assert!(
        run.stdout.contains("typescript:ts,mts,cts"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("tsx:tsx"), "{}", run.stdout);
    assert!(
        run.stdout.contains("javascript:js,mjs,cjs"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("go:go"), "{}", run.stdout);
    assert_eq!(run.stdout.lines().count(), 6, "{}", run.stdout);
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
    // A TempDir removes the copy even when an assertion below fails.
    let dir = TempDir::new("show-hash");
    let file = dir.write("point.rs", &source);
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
            .starts_with("fixtures @ 7 files, 44 decls, 2 errors"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("Foo.java (9 decls)"), "{}", run.stdout);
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
    assert!(run.stdout.contains("Foo.java (9 decls)"), "{}", run.stdout);
    assert!(!run.stdout.contains("class Foo"), "{}", run.stdout);
}

#[test]
fn tree_counts_every_declaration_at_every_depth() {
    for (depth, container, member) in [("0", false, false), ("1", true, false), ("2", true, true)] {
        let run = codec(&["tree", "fixtures", "--depth", depth]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert!(
            run.stdout
                .starts_with("fixtures @ 7 files, 44 decls, 2 errors"),
            "depth {depth}:\n{}",
            run.stdout
        );
        assert!(
            run.stdout.contains("Foo.java (9 decls)"),
            "depth {depth}:\n{}",
            run.stdout
        );
        assert_eq!(
            run.stdout.contains("class Foo"),
            container,
            "depth {depth}:\n{}",
            run.stdout
        );
        assert_eq!(
            run.stdout.contains("field count: int:7"),
            member,
            "depth {depth}:\n{}",
            run.stdout
        );
    }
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
        run.stdout.contains("fixtures/Foo.java @ 1 file, 9 decls"),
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
    let run = codec(&["find", "$A", "--in", "fixtures", "--lang", "python"]);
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

#[test]
fn apply_replace_reindents_a_rust_body() {
    let dir = TempDir::new("replace-rust");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point.total").to_ascii_uppercase();
    let body = "\
pub fn total(xs: &[i32]) -> i32 {
    let mut sum = 100;
    sum
}
";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!run.stdout.contains('\u{1b}'), "agent output must be plain");
    let applied = run.stdout.lines().next().expect("applied line");
    assert!(
        applied.starts_with(&format!("applied {}", file.display())),
        "{applied:?}"
    );
    let file_hash = applied.rsplit_once(" @").expect("hash suffix").1;
    assert_eq!(file_hash.len(), 8, "{applied:?}");
    assert!(file_hash.bytes().all(|b| b.is_ascii_hexdigit()));

    let expected = original.replacen(
        "    pub fn total(xs: &[i32]) -> i32 {\n        let mut sum = 0;\n        for x in xs {\n            sum += x;\n        }\n        sum\n    }\n",
        "    pub fn total(xs: &[i32]) -> i32 {\n        let mut sum = 100;\n        sum\n    }\n",
        1,
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_replace_handles_a_java_method() {
    let dir = TempDir::new("replace-java");
    let file = dir.copy("fixtures/Foo.java");
    let original = read(&file);
    let hash = symbol_hash(&file, "Foo.total:14");
    let body = "\
public int total(List<Integer> items) {
    int sum = 0;
    for (var x : items) {
        sum += x;
    }
    return sum + 1;
}
";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Foo.total:14",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = original.replacen(
        "    public int total(List<Integer> items) {\n        int sum = 0;\n        for (var x : items) {\n            sum += x;\n        }\n        return sum;\n    }\n",
        "    public int total(List<Integer> items) {\n        int sum = 0;\n        for (var x : items) {\n            sum += x;\n        }\n        return sum + 1;\n    }\n",
        1,
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_delete_removes_the_whole_line() {
    let dir = TempDir::new("delete");
    let file = dir.write("two.rs", "fn keep() {}\nfn gone() {}\n");
    let hash = symbol_hash(&file, "gone");
    let yaml = transaction(&[op_yaml("delete", &file, "gone", &hash, None, None)]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(read(&file), "fn keep() {}\n");
}

#[test]
fn apply_insert_before_and_after_place_methods_around_the_target() {
    let dir = TempDir::new("insert-around");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point.total");
    let yaml = transaction(&[
        op_yaml(
            "insert_before",
            &file,
            "Point.total",
            &hash,
            Some("fn before() {}\n"),
            None,
        ),
        op_yaml(
            "insert_after",
            &file,
            "Point.total",
            &hash,
            Some("fn after() {}\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = original
        .replacen(
            "    pub fn total(xs: &[i32]) -> i32 {\n",
            "    fn before() {}\n    pub fn total(xs: &[i32]) -> i32 {\n",
            1,
        )
        .replacen(
            "        sum\n    }\n",
            "        sum\n    }\n    fn after() {}\n",
            1,
        );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_append_child_inserts_before_the_closing_brace() {
    let dir = TempDir::new("append-child");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point:10");
    let yaml = transaction(&[op_yaml(
        "append_child",
        &file,
        "Point:10",
        &hash,
        Some("fn extra() -> i32 { 42 }\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = original.replacen(
        "        sum\n    }\n}\n",
        "        sum\n    }\n    fn extra() -> i32 { 42 }\n}\n",
        1,
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_insert_child_places_a_method_before_the_named_sibling() {
    let dir = TempDir::new("insert-child");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point:10");
    let yaml = transaction(&[op_yaml(
        "insert_child",
        &file,
        "Point:10",
        &hash,
        Some("fn added() -> i32 { 7 }\n"),
        Some("Point.total"),
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = original.replacen(
        "    pub fn total(xs: &[i32]) -> i32 {\n",
        "    fn added() -> i32 { 7 }\n    pub fn total(xs: &[i32]) -> i32 {\n",
        1,
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_dry_run_prints_a_diff_and_writes_nothing() {
    let dir = TempDir::new("dry-run");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point.total");
    let body = "pub fn total(xs: &[i32]) -> i32 {\n    let mut sum = 7;\n    sum\n}\n";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--dry-run", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains(&format!("--- {}\n+++ {}\n", file.display(), file.display())),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("@@ "), "{}", run.stdout);
    assert!(
        run.stdout
            .ends_with("!dry-run: 1 op(s), 1 file(s); nothing written\n"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("applied "), "{}", run.stdout);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_stale_hash_exits_five_and_reports_both_hashes() {
    let dir = TempDir::new("stale");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let current = symbol_hash(&file, "Point.total");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        "00000000",
        Some("fn total() {}\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 5);
    assert!(run.stderr.contains("expected 00000000"), "{}", run.stderr);
    assert!(
        run.stderr.contains(&format!("current  {current}")),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_missing_symbol_with_hash_exits_five() {
    let dir = TempDir::new("missing");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.nope",
        "00000000",
        Some("fn nope() {}\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 5);
    assert!(
        run.stderr.contains("cannot be re-resolved"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("available:"), "{}", run.stderr);
    assert!(run.stderr.contains("Point.total"), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_invalid_body_exits_four_without_writing() {
    let dir = TempDir::new("invalid-body");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point.total");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        &hash,
        Some("pub fn total(xs: &[i32]) -> i32 {\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 4, "{}", run.stderr);
    assert!(run.stderr.contains("re-parse"), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_multi_file_transaction_is_all_or_nothing() {
    let dir = TempDir::new("multi-file");
    let rust = dir.copy("fixtures/point.rs");
    let java = dir.copy("fixtures/Foo.java");
    let rust_original = read(&rust);
    let java_original = read(&java);

    let yaml = transaction(&[
        op_yaml(
            "replace",
            &rust,
            "Point.total",
            &symbol_hash(&rust, "Point.total"),
            Some("pub fn total(xs: &[i32]) -> i32 {\n    let mut sum = 1;\n    sum\n}\n"),
            None,
        ),
        op_yaml(
            "replace",
            &java,
            "Foo.total:14",
            &symbol_hash(&java, "Foo.total:14"),
            Some("public int total(List<Integer> items) {\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 4, "{}", run.stderr);
    assert!(run.stderr.contains("Foo.java"), "{}", run.stderr);
    assert_eq!(read(&rust), rust_original);
    assert_eq!(read(&java), java_original);
}

#[test]
fn apply_malformed_yaml_exits_two() {
    let dir = TempDir::new("bad-yaml");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);

    let run = codec_stdin(
        &["apply", "-", "--no-fmt"],
        "ops:\n  - op: replace\n    target: [\n",
    );

    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("invalid transaction YAML"),
        "{}",
        run.stderr
    );
    assert_eq!(read(&file), original);
}

#[test]
fn apply_overlapping_edits_exit_two() {
    let dir = TempDir::new("overlap");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &file,
            "Point:10",
            &symbol_hash(&file, "Point:10"),
            Some("impl Point {}\n"),
            None,
        ),
        op_yaml(
            "replace",
            &file,
            "Point.origin",
            &symbol_hash(&file, "Point.origin"),
            Some("pub fn origin() -> Self { Self { x: 1.0, y: 0.0 } }\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("overlapping"), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_rejects_a_java_multi_declarator_field() {
    let dir = TempDir::new("multi-declarator");
    let file = dir.copy("fixtures/Foo.java");
    let original = read(&file);
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Foo.name",
        &symbol_hash(&file, "Foo.name"),
        Some("private String name;\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("shares its line"), "{}", run.stderr);
    assert!(run.stderr.contains("as a whole"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_dirty_target_exits_three() {
    let dir = TempDir::new("dirty");
    let file = dir.copy("fixtures/broken.rs");
    let original = read(&file);
    let yaml = transaction(&[op_yaml("delete", &file, "good", "00000000", None, None)]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 3, "{}", run.stderr);
    assert!(run.stderr.contains("syntax error"), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_formats_with_rustfmt_by_default() {
    let dir = TempDir::new("rustfmt");
    let file = dir.copy("fixtures/point.rs");
    let hash = symbol_hash(&file, "Point.total");
    let body = "\
pub fn total(xs: &[i32]) -> i32 {
let mut sum=0;
for x in xs { sum+=x; }
sum
}
";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.starts_with("applied "), "{}", run.stdout);

    let check = Command::new("rustfmt")
        .args(["--edition", "2024", "--check"])
        .arg(&file)
        .output()
        .expect("run rustfmt --check");
    assert!(
        check.status.success(),
        "rustfmt would still change the file: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn apply_rejects_incomplete_ops() {
    let dir = TempDir::new("incomplete");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "Point.total");

    let missing_hash = format!(
        "ops:\n  - op: replace\n    target: \"{}::Point.total\"\n    body: |\n      fn total() {{}}\n",
        file.display()
    );
    let unknown_op = format!(
        "ops:\n  - op: move\n    target: \"{}::Point.total\"\n    hash: \"{hash}\"\n    body: |\n      fn total() {{}}\n",
        file.display()
    );
    let body_on_delete = format!(
        "ops:\n  - op: delete\n    target: \"{}::Point.total\"\n    hash: \"{hash}\"\n    body: |\n      fn total() {{}}\n",
        file.display()
    );
    let unknown_field = format!(
        "ops:\n  - op: replace\n    target: \"{}::Point.total\"\n    hash: \"{hash}\"\n    note: extra\n    body: |\n      fn total() {{}}\n",
        file.display()
    );

    for yaml in [missing_hash, unknown_op, body_on_delete, unknown_field] {
        let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);
        assert_eq!(run.code, 2, "{}", run.stderr);
        assert_eq!(read(&file), original);
    }
}

#[test]
fn apply_accepts_hash_spellings() {
    let dir = TempDir::new("hash-spellings");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);

    for hash in ["\"#12345678\"", "12345678"] {
        let yaml = format!(
            "ops:\n  - op: replace\n    target: \"{}::Point.total\"\n    hash: {hash}\n    body: |\n      fn total() {{}}\n",
            file.display()
        );
        let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);
        assert_eq!(run.code, 5, "hash {hash}: {}", run.stderr);
        assert!(
            run.stderr.contains("expected 12345678"),
            "hash {hash}: {}",
            run.stderr
        );
        assert_eq!(read(&file), original);
    }
}

#[test]
fn apply_missing_java_formatter_exits_two_without_writing() {
    let dir = TempDir::new("no-clang-format");
    let file = dir.copy("fixtures/Foo.java");
    let original = read(&file);
    let hash = symbol_hash(&file, "Foo.total:14");
    let body = "\
public int total(List<Integer> items) {
return 42;
}
";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Foo.total:14",
        &hash,
        Some(body),
        None,
    )]);

    // An empty PATH makes the formatter lookup fail without affecting codec.
    let run = codec_stdin_with(&["apply", "-"], &yaml, Some("/nonexistent"));

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("clang-format"), "{}", run.stderr);
    assert!(run.stderr.contains("--no-fmt"), "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_formats_java_when_clang_format_is_available() {
    if Command::new("clang-format")
        .arg("--version")
        .output()
        .is_err()
    {
        return; // The missing-tool path is covered by the previous test.
    }
    let dir = TempDir::new("clang-format");
    let file = dir.copy("fixtures/Foo.java");
    let hash = symbol_hash(&file, "Foo.total:14");
    let body = "\
public int total(List<Integer> items) {
return 42;
}
";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Foo.total:14",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        read(&file).contains("        return 42;"),
        "{}",
        read(&file)
    );
}

#[test]
fn apply_replaces_a_single_java_field() {
    let dir = TempDir::new("single-field");
    let file = dir.copy("fixtures/Foo.java");
    let original = read(&file);
    let hash = symbol_hash(&file, "Foo.count");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Foo.count",
        &hash,
        Some("private int count = 1;\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = original.replacen(
        "    private int count;\n",
        "    private int count = 1;\n",
        1,
    );
    assert_ne!(expected, original, "fixture field changed shape");
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_merges_two_spellings_of_one_file() {
    let dir = TempDir::new("spellings");
    let file = dir.write("dup.rs", "fn a() {}\nfn b() {}\n");
    let other = dir.path.join("./dup.rs");
    assert_ne!(
        file.display().to_string(),
        other.display().to_string(),
        "the two spellings must differ on the command line"
    );
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &file,
            "a",
            &symbol_hash(&file, "a"),
            Some("fn a() { let x = 1; }\n"),
            None,
        ),
        op_yaml(
            "replace",
            &other,
            "b",
            &symbol_hash(&other, "b"),
            Some("fn b() { let y = 2; }\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        "fn a() { let x = 1; }\nfn b() { let y = 2; }\n"
    );
    let applied: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with("applied "))
        .collect();
    assert_eq!(applied.len(), 1, "{}", run.stdout);
    assert!(
        applied[0].starts_with(&format!("applied {} @", file.display())),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_unresolvable_path_exits_one() {
    let dir = TempDir::new("unresolvable");
    let missing = dir.path.join("missing.rs");
    let yaml = transaction(&[op_yaml(
        "replace",
        &missing,
        "a",
        "00000000",
        Some("fn a() {}\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stderr.contains("cannot resolve"), "{}", run.stderr);
    assert!(run.stderr.contains("nothing was written"), "{}", run.stderr);
}

#[test]
fn apply_keeps_a_multiline_rust_raw_string_verbatim() {
    let dir = TempDir::new("raw-string");
    let file = dir.write(
        "raw.rs",
        "struct S;\n\nimpl S {\n    fn text() -> &'static str {\n        \"old\"\n    }\n}\n",
    );
    let hash = symbol_hash(&file, "S.text");
    let body = "fn text() -> &'static str {\n    let s = r#\"line one\nline two\"#;\n    s\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "S.text", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains("let s = r#\"line one\nline two\"#;"),
        "the literal gained indentation:\n{written}"
    );
    // The re-parse inside apply covers syntax; show confirms the handle resolves.
    let shown = codec(&["show", &format!("{}::S.text", file.display())]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
}

#[test]
fn apply_keeps_a_java_text_block_verbatim() {
    let dir = TempDir::new("text-block");
    let file = dir.write(
        "Block.java",
        "class Block {\n    static String text() {\n        return \"old\";\n    }\n}\n",
    );
    let hash = symbol_hash(&file, "Block.text");
    let body = "static String text() {\n    return \"\"\"\n  text\n\"\"\";\n}\n";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Block.text",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains("return \"\"\"\n  text\n\"\"\";"),
        "the text block's inner line changed:\n{written}"
    );
    let shown = codec(&["show", &format!("{}::Block.text", file.display())]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
}

#[test]
fn apply_uses_the_project_rustfmt_config() {
    let dir = TempDir::new("rustfmt-config");
    dir.write("rustfmt.toml", "max_width = 40\n");
    let file = dir.write("long.rs", "fn target() -> i32 {\n    0\n}\n");
    let hash = symbol_hash(&file, "target");
    let body = "fn target(first_argument: i32, second_argument: i32, third_argument: i32) -> i32 {\n    first_argument + second_argument + third_argument\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains("fn target(\n    first_argument: i32,"),
        "rustfmt.toml beside the file was ignored:\n{written}"
    );
    assert!(
        written.lines().all(|line| line.chars().count() <= 40),
        "a line exceeds max_width = 40:\n{written}"
    );
    let check = Command::new("rustfmt")
        .args(["--edition", "2024", "--check"])
        .arg(&file)
        .output()
        .expect("run rustfmt --check");
    assert!(
        check.status.success(),
        "rustfmt would still change the file: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[cfg(unix)]
#[test]
fn apply_writes_through_a_symlink() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new("symlink");
    let real = dir.write("sym.rs", "fn a() {}\n");
    let link = dir.path.join("link.rs");
    symlink(&real, &link).expect("create symlink");
    let hash = symbol_hash(&link, "a");
    let yaml = transaction(&[op_yaml(
        "replace",
        &link,
        "a",
        &hash,
        Some("fn a() { let x = 1; }\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(read(&real), "fn a() { let x = 1; }\n");
    let metadata = std::fs::symlink_metadata(&link).expect("link metadata");
    assert!(
        metadata.file_type().is_symlink(),
        "the symlink was replaced by a regular file"
    );
    assert!(
        run.stdout
            .contains(&format!("applied {} @", link.display())),
        "{}",
        run.stdout
    );
}

#[cfg(unix)]
#[test]
fn apply_write_failure_exits_six() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("write-failure");
    let file = dir.write("one.rs", "fn a() {}\n");
    let original = read(&file);
    let hash = symbol_hash(&file, "a");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "a",
        &hash,
        Some("fn a() { let x = 1; }\n"),
        None,
    )]);

    std::fs::set_permissions(&dir.path, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    if std::fs::write(dir.path.join("probe"), b"").is_ok() {
        // This user bypasses directory permissions (root); nothing to test.
        let _ = std::fs::remove_file(dir.path.join("probe"));
        std::fs::set_permissions(&dir.path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        return;
    }
    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);
    std::fs::set_permissions(&dir.path, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    assert_eq!(run.code, 6, "{}", run.stderr);
    assert!(run.stderr.contains("cannot write"), "{}", run.stderr);
    assert!(
        run.stderr.contains("no file was left modified"),
        "{}",
        run.stderr
    );
    assert_eq!(read(&file), original);
}

#[cfg(unix)]
#[test]
fn apply_rollback_restores_the_first_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("rollback");
    let first_dir = dir.path.join("a");
    let second_dir = dir.path.join("b");
    std::fs::create_dir_all(&first_dir).expect("first dir");
    std::fs::create_dir_all(&second_dir).expect("second dir");
    let first = first_dir.join("one.rs");
    let second = second_dir.join("two.rs");
    std::fs::write(&first, "fn a() {}\n").expect("write first");
    std::fs::write(&second, "fn b() {}\n").expect("write second");
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &first,
            "a",
            &symbol_hash(&first, "a"),
            Some("fn a() { let x = 1; }\n"),
            None,
        ),
        op_yaml(
            "replace",
            &second,
            "b",
            &symbol_hash(&second, "b"),
            Some("fn b() { let y = 2; }\n"),
            None,
        ),
    ]);

    std::fs::set_permissions(&second_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    if std::fs::write(second_dir.join("probe"), b"").is_ok() {
        // This user bypasses directory permissions (root); nothing to test.
        let _ = std::fs::remove_file(second_dir.join("probe"));
        std::fs::set_permissions(&second_dir, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        return;
    }
    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);
    std::fs::set_permissions(&second_dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    assert_eq!(run.code, 6, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("restored 1 file(s); no file was left modified"),
        "{}",
        run.stderr
    );
    assert_eq!(read(&first), "fn a() {}\n");
    assert_eq!(read(&second), "fn b() {}\n");
}

#[test]
fn apply_reports_each_changed_file() {
    let dir = TempDir::new("two-files");
    let rust = dir.copy("fixtures/point.rs");
    let java = dir.copy("fixtures/Foo.java");
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &rust,
            "Point.total",
            &symbol_hash(&rust, "Point.total"),
            Some("pub fn total(xs: &[i32]) -> i32 {\n    1\n}\n"),
            None,
        ),
        op_yaml(
            "replace",
            &java,
            "Foo.total:14",
            &symbol_hash(&java, "Foo.total:14"),
            Some("public int total(List<Integer> items) {\n    return 1;\n}\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let applied: Vec<&str> = run.stdout.lines().collect();
    assert_eq!(applied.len(), 2, "{}", run.stdout);
    assert!(
        applied
            .iter()
            .any(|line| line.starts_with(&format!("applied {} @", rust.display()))),
        "{}",
        run.stdout
    );
    assert!(
        applied
            .iter()
            .any(|line| line.starts_with(&format!("applied {} @", java.display()))),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_insert_after_the_last_line_without_a_newline() {
    let dir = TempDir::new("insert-after-eof");
    let file = dir.write("eof.rs", "fn first() {}\nfn last() {}");
    let yaml = transaction(&[op_yaml(
        "insert_after",
        &file,
        "last",
        &symbol_hash(&file, "last"),
        Some("fn appended() {}\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        "fn first() {}\nfn last() {}\nfn appended() {}\n"
    );
}

#[test]
fn apply_delete_removes_the_last_line_without_a_newline() {
    let dir = TempDir::new("delete-eof");
    let file = dir.write("eof.rs", "fn keep() {}\nfn gone() {}");
    let yaml = transaction(&[op_yaml(
        "delete",
        &file,
        "gone",
        &symbol_hash(&file, "gone"),
        None,
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(read(&file), "fn keep() {}\n");
}

#[test]
fn apply_append_child_to_an_empty_impl() {
    let dir = TempDir::new("append-empty");
    let file = dir.write("empty.rs", "struct Point;\n\nimpl Point {}\n");
    let yaml = transaction(&[op_yaml(
        "append_child",
        &file,
        "Point:3",
        &symbol_hash(&file, "Point:3"),
        Some("fn extra() -> i32 { 42 }\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        "struct Point;\n\nimpl Point {\n    fn extra() -> i32 { 42 }\n}\n"
    );
}

#[test]
fn apply_keeps_crlf_line_endings() {
    let dir = TempDir::new("crlf");
    let file = dir.write_bytes("crlf.rs", b"fn a() {}\r\nfn b() {}\r\n");
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &file,
            "a",
            &symbol_hash(&file, "a"),
            Some("fn a() {\n    let x = 1;\n}\n"),
            None,
        ),
        op_yaml(
            "insert_after",
            &file,
            "b",
            &symbol_hash(&file, "b"),
            Some("fn c() {}\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let bytes = std::fs::read(&file).expect("read crlf file");
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            assert!(
                index > 0 && bytes[index - 1] == b'\r',
                "bare LF at byte {index}"
            );
        }
    }
    assert_eq!(
        read(&file),
        "fn a() {\r\n    let x = 1;\r\n}\r\nfn b() {}\r\nfn c() {}\r\n"
    );
}

#[cfg(unix)]
#[test]
fn apply_preserves_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("permissions");
    let file = dir.write("mode.rs", "fn a() {}\n");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).expect("chmod");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "a",
        &symbol_hash(&file, "a"),
        Some("fn a() { let x = 1; }\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let mode = std::fs::metadata(&file)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o640);
}

#[test]
fn apply_reads_the_edition_from_the_nearest_cargo_toml() {
    let dir = TempDir::new("cargo-edition");
    dir.write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nedition = \"2015\"\n",
    );
    let file = dir.write("async.rs", "async fn target() {}\n");
    let hash = symbol_hash(&file, "target");
    let body = "async fn target() {\n    let _ = 1;\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    // The fallback edition 2024 accepts this file; the project says 2015, so
    // rustfmt rejects `async fn` and nothing is written.
    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("rustfmt failed"), "{}", run.stderr);
    assert_eq!(read(&file), "async fn target() {}\n");
}

#[test]
fn apply_rustfmt_ignores_the_callers_config() {
    let caller = TempDir::new("caller-config");
    caller.write("rustfmt.toml", "max_width = 40\n");
    let target = TempDir::new("target-no-config");
    let file = target.write("long.rs", "fn target() -> i32 {\n    0\n}\n");
    let hash = symbol_hash(&file, "target");
    let signature = "fn target(first_argument: i32, second_argument: i32) -> i32 {";
    let body = format!("{signature}\n    first_argument + second_argument\n}}\n");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "target",
        &hash,
        Some(&body),
        None,
    )]);

    let run = codec_stdin_cwd(&["apply", "-"], &yaml, &caller.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains(signature),
        "the caller's rustfmt.toml leaked into the target:\n{written}"
    );
}

#[test]
fn apply_normalizes_a_crlf_body_in_an_lf_file() {
    let dir = TempDir::new("crlf-body");
    let file = dir.write("lf.rs", "fn a() {}\nfn b() {}\n");
    let hash = symbol_hash(&file, "a");
    let yaml = format!(
        "ops:\n  - op: replace\n    target: \"{}::a\"\n    hash: \"{hash}\"\n    body: \"fn a() {{\\r\\n    let x = 1;\\r\\n}}\\r\\n\"\n",
        file.display()
    );

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(!written.contains('\r'), "mixed endings:\n{written:?}");
    assert_eq!(written, "fn a() {\n    let x = 1;\n}\nfn b() {}\n");
}

#[test]
fn apply_formats_a_multiline_rust_literal_without_changing_it() {
    let dir = TempDir::new("raw-string-formatted");
    let file = dir.write(
        "raw.rs",
        "struct S;\n\nimpl S {\n    fn text() -> &'static str {\n        \"old\"\n    }\n}\n",
    );
    let hash = symbol_hash(&file, "S.text");
    let body = "fn text() -> &'static str {\n    let s = r#\"line one\nline two\"#;\n    s\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "S.text", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains("let s = r#\"line one\nline two\"#;"),
        "the literal changed during formatting:\n{written}"
    );
    let check = Command::new("rustfmt")
        .args(["--edition", "2024", "--check"])
        .arg(&file)
        .output()
        .expect("run rustfmt --check");
    assert!(
        check.status.success(),
        "rustfmt would still change the file: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn apply_formats_a_java_text_block_without_changing_it() {
    if Command::new("clang-format")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let dir = TempDir::new("text-block-formatted");
    let file = dir.write(
        "Block.java",
        "class Block {\n    static String text() {\n        return \"old\";\n    }\n}\n",
    );
    let hash = symbol_hash(&file, "Block.text");
    let body = "static String text() {\n    return \"\"\"\n  text\n\"\"\";\n}\n";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Block.text",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(
        written.contains("\"\"\"\n  text\n\"\"\""),
        "the text block changed during formatting:\n{written}"
    );
}

#[test]
fn apply_replacing_a_java_text_block_with_the_shown_body_is_idempotent() {
    let dir = TempDir::new("text-block-round-trip");
    let file = dir.write(
        "Repo.java",
        "interface Repo {\n    @Query(\"\"\"\n            select 1\n            \"\"\")\n    int q();\n}\n",
    );
    let original = read(&file);
    let body = shown_body(&file, "Repo.q");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Repo.q",
        &symbol_hash(&file, "Repo.q"),
        Some(&body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        original,
        "a copied text-block body changed indentation"
    );
}

#[test]
fn apply_replacing_a_local_text_block_with_the_shown_body_is_idempotent() {
    let dir = TempDir::new("text-block-local-round-trip");
    let file = dir.write(
        "Repo.java",
        "class Repo {\n    String q() {\n        return \"\"\"\n                select 1\n                \"\"\";\n    }\n}\n",
    );
    let original = read(&file);
    let body = shown_body(&file, "Repo.q");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Repo.q",
        &symbol_hash(&file, "Repo.q"),
        Some(&body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        original,
        "a copied local text-block body changed indentation"
    );
}

#[test]
fn apply_lands_a_column_zero_java_text_block_at_the_target_indent() {
    let dir = TempDir::new("text-block-column-zero");
    let file = dir.write(
        "Repo.java",
        "interface Repo {\n    @Query(\"\"\"\n            select 1\n            \"\"\")\n    int q();\n}\n",
    );
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Repo.q",
        &symbol_hash(&file, "Repo.q"),
        Some("@Query(\"\"\"\n        select 1\n        \"\"\")\nint q();\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        "interface Repo {\n    @Query(\"\"\"\n        select 1\n        \"\"\")\n    int q();\n}\n",
        "the declaration did not land at the target indentation, or the text block moved"
    );
}

#[test]
fn apply_changing_only_the_text_block_keeps_the_declaration_indentation() {
    let dir = TempDir::new("text-block-content-change");
    let file = dir.write(
        "Repo.java",
        "interface Repo {\n    @Query(\"\"\"\n            select 1\n            \"\"\")\n    int q();\n}\n",
    );
    let body = shown_body(&file, "Repo.q").replace("select 1", "select 2");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Repo.q",
        &symbol_hash(&file, "Repo.q"),
        Some(&body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        read(&file),
        "interface Repo {\n    @Query(\"\"\"\n            select 2\n            \"\"\")\n    int q();\n}\n",
        "a text-block content change must not move the declaration"
    );
}

#[test]
fn apply_replacing_with_the_shown_body_is_idempotent() {
    let dir = TempDir::new("idempotent");
    let file = dir.copy("fixtures/point.rs");
    let original = read(&file);
    let shown = codec(&["show", &format!("{}::Point.total", file.display())]);
    assert_eq!(shown.code, 0, "{}", shown.stderr);
    let body: Vec<&str> = shown.stdout.lines().skip(1).collect();
    assert!(!body.is_empty(), "show printed no body");
    let body = format!("{}\n", body.join("\n"));
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Point.total",
        &symbol_hash(&file, "Point.total"),
        Some(&body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(read(&file), original, "a copied body changed indentation");
}

#[test]
fn check_parse_only_reports_syntax_errors() {
    let run = codec(&["check", "--parse-only", "fixtures/broken.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("fixtures/broken.rs:5-7 error parse syntax error"),
        "{}",
        run.stdout
    );
    assert_eq!(
        run.stdout
            .lines()
            .filter(|line| line.starts_with("fixtures/broken.rs:"))
            .count(),
        1,
        "{}",
        run.stdout
    );
    // A syntax check reports rows; it is not a `find` scan with a footer.
    assert!(!run.stdout.contains("!errors"), "{}", run.stdout);
}

#[test]
fn check_parse_only_clean_file_is_silent() {
    let run = codec(&["check", "--parse-only", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
}

#[test]
fn check_reports_generic_diagnostics() {
    let dir = generic_check_project("check-generic");
    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "src/a.rs:2-2 error - boom\n");
}

#[test]
fn check_parses_cargo_json() {
    let available = Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    if !available {
        eprintln!("skipping: cargo is unavailable");
        return;
    }

    let dir = TempDir::new("check-cargo-json");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"cargo check --quiet --message-format=json\"\n",
    );
    dir.write(
        "Cargo.toml",
        "[package]\nname = \"codec-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    );
    dir.write(
        "src/main.rs",
        "fn main() {\n    let _x: u32 = \"nope\";\n}\n",
    );

    let run = codec_in(&["check", "src/main.rs"], &dir.path);
    assert_eq!(
        run.code, 0,
        "stderr: {}\nstdout: {}",
        run.stderr, run.stdout
    );
    assert!(run.stdout.contains("error E0308"), "{}", run.stdout);
    assert!(run.stdout.contains("mismatched types"), "{}", run.stdout);
    // The raw JSON envelope, including `rendered`, never reaches the row.
    assert!(!run.stdout.contains("\"rendered\""), "{}", run.stdout);
}

#[test]
fn check_missing_command_exits_two() {
    let dir = TempDir::new("check-missing-command");
    dir.write(".codec.toml", "[rust]\nformat = \"rustfmt\"\n");
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("rust"), "{}", run.stderr);
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
}

#[test]
fn check_missing_tool_exits_two() {
    let dir = TempDir::new("check-missing-tool");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"codec-no-such-tool-xyz\"\n",
    );
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("codec-no-such-tool-xyz"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
    assert!(!run.stderr.contains("panicked"), "{}", run.stderr);
}

#[test]
fn check_filters_to_requested_paths() {
    let dir = TempDir::new("check-filtered");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"echo 'src/other.rs:1:1: error: elsewhere'\"\n",
    );
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("!filtered: 1 diagnostic(s) outside the requested paths"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("src/other.rs:"), "{}", run.stdout);
}

#[test]
fn check_rejects_missing_path_and_unsupported_file() {
    let dir = TempDir::new("check-bad-paths");

    let missing = codec_in(&["check", "nope.rs"], &dir.path);
    assert_eq!(missing.code, 1, "{}", missing.stderr);
    assert!(
        missing.stderr.contains("no such path"),
        "{}",
        missing.stderr
    );

    dir.write("notes.txt", "hello\n");
    let unsupported = codec_in(&["check", "notes.txt"], &dir.path);
    assert_eq!(unsupported.code, 2, "{}", unsupported.stderr);
    assert!(
        unsupported.stderr.contains("unsupported file type"),
        "{}",
        unsupported.stderr
    );
}

#[test]
fn check_no_config_exits_two() {
    let dir = TempDir::new("check-no-config");
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("no .codec.toml found"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("--parse-only"), "{}", run.stderr);
}

#[test]
fn check_is_deterministic() {
    let dir = generic_check_project("check-deterministic");
    let first = codec_in(&["check", "src/a.rs"], &dir.path);
    let second = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stderr, second.stderr);
}

#[test]
fn check_unknown_config_key_exits_two() {
    let dir = TempDir::new("check-unknown-key");
    dir.write(".codec.toml", "[rust]\nchek = \"cargo check\"\n");
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
    assert!(run.stderr.contains("unknown field"), "{}", run.stderr);
}

/// A `.codec.toml` whose Rust check reports one error when the target contains
/// `BAD`, and no diagnostics otherwise. The `\n` is a TOML escape, so the
/// command handed to `sh -c` contains the newline that `printf` prints.
const BAD_CHECK: &str = "[rust]\ncheck = \"grep -q BAD {file} && printf '%s:1:1: error: bad code\\n' {file} || true\"\n";

/// A small Rust file whose `target` function is easy to replace.
fn verify_target(dir: &TempDir) -> PathBuf {
    dir.write("lib.rs", "fn target() -> i32 {\n    1\n}\n")
}

#[test]
fn apply_uses_the_configured_formatter() {
    let dir = TempDir::new("configured-formatter");
    dir.write(
        ".codec.toml",
        "[rust]\nformat = \"sed 's/PLACEHOLDER/REPLACED/'\"\n",
    );
    let file = verify_target(&dir);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    let PLACEHOLDER = 1;\n    PLACEHOLDER\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(!written.contains("PLACEHOLDER"), "{written}");
    assert!(written.contains("let REPLACED = 1;"), "{written}");
    assert!(written.contains("    REPLACED\n"), "{written}");
}

#[test]
fn apply_missing_configured_formatter_exits_two() {
    let dir = TempDir::new("configured-formatter-missing");
    dir.write(
        ".codec.toml",
        "[rust]\nformat = \"codec-no-such-formatter-xyz\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("codec-no-such-formatter-xyz"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
    assert!(run.stderr.contains("was not found"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_verify_rolls_back_on_check_error() {
    let dir = TempDir::new("verify-error");
    dir.write(".codec.toml", BAD_CHECK);
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    let BAD = 1;\n    BAD\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(
        run.code, 7,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert_eq!(read(&file), original, "the file was not restored");
    assert!(run.stdout.contains("--- "), "{}", run.stdout);
    assert!(run.stdout.contains("+++ "), "{}", run.stdout);
    assert!(
        run.stdout.contains("lib.rs:1-1 error - bad code"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!verify-failed: 1 error(s); rolled back 1 file(s)"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("applied "), "{}", run.stdout);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
}

#[test]
fn apply_verify_accepts_a_clean_edit() {
    let dir = TempDir::new("verify-clean");
    dir.write(".codec.toml", BAD_CHECK);
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    let GOOD = 1;\n    GOOD\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_ne!(read(&file), original);
    assert!(run.stdout.contains("--- "), "{}", run.stdout);
    assert!(run.stdout.contains("+++ "), "{}", run.stdout);
    assert!(run.stdout.contains("applied "), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("!verified: 0 diagnostic(s), 0 error(s)"),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_verify_reports_warnings_without_rollback() {
    let dir = TempDir::new("verify-warning");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"printf '%s:1:1: warning: beware\\n' {file}\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_ne!(read(&file), original);
    assert!(
        run.stdout.contains("lib.rs:1-1 warning - beware"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!verified: 1 diagnostic(s), 0 error(s)"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("!verify-failed"), "{}", run.stdout);
}

#[test]
fn apply_verify_requires_a_check_command() {
    let dir = TempDir::new("verify-no-check");
    dir.write(
        ".codec.toml",
        "[rust]\nformat = \"rustfmt --edition 2024 --emit stdout\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("no check command"), "{}", run.stderr);
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_verify_rejects_dry_run() {
    let dir = TempDir::new("verify-dry-run");
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--dry-run", "--verify"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("--dry-run"), "{}", run.stderr);
    assert!(run.stderr.contains("--verify"), "{}", run.stderr);
    assert_eq!(read(&file), original);
}

#[test]
fn apply_verify_missing_tool_rolls_back() {
    let dir = TempDir::new("verify-missing-tool");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"codec-no-such-checker-xyz\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("codec-no-such-checker-xyz"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains(".codec.toml"), "{}", run.stderr);
    assert!(
        run.stderr.contains("rolled back 1 file(s)"),
        "{}",
        run.stderr
    );
    assert_eq!(read(&file), original);
}

#[test]
fn apply_verify_rolls_back_all_files() {
    let dir = TempDir::new("verify-all-files");
    dir.write(".codec.toml", BAD_CHECK);
    let bad = verify_target(&dir);
    let good = dir.write("other.rs", "fn other() -> i32 {\n    1\n}\n");
    let bad_original = read(&bad);
    let good_original = read(&good);
    let yaml = transaction(&[
        op_yaml(
            "replace",
            &bad,
            "target",
            &symbol_hash(&bad, "target"),
            Some("fn target() -> i32 {\n    let BAD = 1;\n    BAD\n}\n"),
            None,
        ),
        op_yaml(
            "replace",
            &good,
            "other",
            &symbol_hash(&good, "other"),
            Some("fn other() -> i32 {\n    2\n}\n"),
            None,
        ),
    ]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(
        run.code, 7,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert_eq!(read(&bad), bad_original, "bad.rs was not restored");
    assert_eq!(read(&good), good_original, "other.rs was not restored");
    assert_eq!(run.stdout.matches("--- ").count(), 2, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("!verify-failed: 1 error(s); rolled back 2 file(s)"),
        "{}",
        run.stdout
    );
}

/// Whether `cargo` can run here. Cargo-backed tests skip when it cannot.
fn cargo_available() -> bool {
    Command::new("cargo")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// A Cargo workspace whose member carries its own `.codec.toml`. Cargo reports
/// the member's files relative to the workspace root, above the config.
fn workspace_project(tag: &str) -> TempDir {
    let dir = TempDir::new(tag);
    dir.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"member\"]\nresolver = \"2\"\n",
    );
    dir.write(
        "member/Cargo.toml",
        "[package]\nname = \"codec-check-member\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    dir.write(
        "member/.codec.toml",
        "[rust]\ncheck = \"cargo check --quiet --message-format=json\"\n",
    );
    dir.write(
        "member/src/main.rs",
        "fn helper() -> i32 {\n    1\n}\n\nfn main() {\n    let _x: u32 = helper();\n}\n",
    );
    dir
}

#[test]
fn check_resolves_a_workspace_member_path() {
    if !cargo_available() {
        eprintln!("skipping: cargo is unavailable");
        return;
    }

    let dir = workspace_project("check-workspace");
    let member = dir.path.join("member");
    dir.write(
        "member/src/main.rs",
        "fn main() {\n    let _x: u32 = \"nope\";\n}\n",
    );

    let run = codec_in(&["check", "src/main.rs"], &member);

    assert_eq!(
        run.code, 0,
        "stderr: {}\nstdout: {}",
        run.stderr, run.stdout
    );
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with("src/main.rs:"))
        .collect();
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("error E0308"), "{}", run.stdout);
    assert!(!run.stdout.contains("!filtered"), "{}", run.stdout);
}

#[test]
fn apply_verify_rolls_back_a_workspace_member_error() {
    if !cargo_available() {
        eprintln!("skipping: cargo is unavailable");
        return;
    }

    let dir = workspace_project("verify-workspace");
    let member = dir.path.join("member");
    let file = member.join("src/main.rs");
    let original = read(&file);
    let hash = symbol_hash(&file, "helper");
    let body = "fn helper() -> i32 {\n    \"nope\"\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "helper", &hash, Some(body), None)]);

    let run = codec_stdin_cwd(&["apply", "-", "--verify"], &yaml, &member);

    assert_eq!(
        run.code, 7,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert_eq!(read(&file), original, "the file was not restored");
    assert!(run.stdout.contains("error E0308"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!verify-failed:") && run.stdout.contains("rolled back 1 file(s)"),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_verify_outside_any_project_exits_two() {
    // The caller's directory is the repository root, which has its own
    // `.codec.toml`; the target lives outside any project.
    let dir = TempDir::new("verify-no-project");
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("no .codec.toml found from"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("--parse-only"), "{}", run.stderr);
    assert_eq!(read(&file), original, "the file was written");
}

/// A check that reports one warning and exits non-zero: a broken check, not a
/// successful run with warnings.
const WARNING_FAILING_CHECK: &str =
    "[rust]\ncheck = \"printf '%s:1:1: warning: beware\\n' {file}; exit 3\"\n";

#[test]
fn check_nonzero_exit_with_only_warnings_exits_two() {
    let dir = TempDir::new("check-warning-exit");
    dir.write(".codec.toml", WARNING_FAILING_CHECK);
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(
        run.stderr.contains("exited with exit status: 3"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("beware"), "{}", run.stderr);
}

#[test]
fn apply_verify_rolls_back_a_broken_check_exit() {
    let dir = TempDir::new("verify-warning-exit");
    dir.write(".codec.toml", WARNING_FAILING_CHECK);
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert_eq!(read(&file), original, "the file was not restored");
    assert!(
        run.stderr.contains("rolled back 1 file(s)"),
        "{}",
        run.stderr
    );
}

#[test]
fn apply_verify_summary_counts_filtered_rows() {
    let dir = TempDir::new("verify-filtered");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"printf '%s:1:1: warning: beware\\n' {file}; printf 'src/other.rs:1:1: error: elsewhere\\n'\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_ne!(read(&file), original);
    assert!(
        run.stdout
            .contains("!verified: 1 diagnostic(s), 0 error(s); 1 filtered"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!filtered: 1 diagnostic(s) outside the requested paths"),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_formats_a_large_file_without_deadlock() {
    let dir = TempDir::new("formatter-large-file");
    dir.write(".codec.toml", "[rust]\nformat = \"cat\"\n");
    let mut text = String::from("fn target() -> i32 {\n    1\n}\n");
    for _ in 0..60_000 {
        text.push_str("// padding padding padding padding\n");
    }
    assert!(text.len() > 1_000_000, "the fixture must exceed 1 MB");
    let file = dir.write("lib.rs", &text);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(written.contains("    2\n"), "the edit was not applied");
    assert!(written.len() > 1_000_000, "the padding was truncated");
}

/// A check that changes the file after the transaction wrote it, then reports
/// an error. Rollback must not overwrite the checker's change.
const APPENDING_CHECK: &str =
    "[rust]\ncheck = \"printf '// changed\\n' >> {file}; printf '%s:1:1: error: bad\\n' {file}\"\n";

#[test]
fn apply_verify_does_not_overwrite_a_file_changed_by_the_checker() {
    let dir = TempDir::new("verify-concurrent-change");
    dir.write(".codec.toml", APPENDING_CHECK);
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(
        run.code, 6,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    let current = read(&file);
    assert_ne!(current, original);
    assert!(
        current.ends_with("// changed\n"),
        "the checker's change was lost: {current}"
    );
    assert!(
        run.stderr.contains("changed during rollback; not restored"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("lib.rs"), "{}", run.stderr);
}

/// A cargo diagnostic without spans, as a linker failure arrives.
const SPANLESS_CHECK: &str = r#"[rust]
check = "echo '{\"reason\":\"compiler-message\",\"message\":{\"level\":\"error\",\"message\":\"link failed\",\"spans\":[],\"code\":null}}'"
"#;

#[test]
fn check_reports_a_spanless_cargo_error() {
    let dir = TempDir::new("check-spanless");
    dir.write(".codec.toml", SPANLESS_CHECK);
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "-:0-0 error - link failed\n");
}

#[test]
fn apply_verify_rolls_back_a_spanless_error() {
    let dir = TempDir::new("verify-spanless");
    dir.write(".codec.toml", SPANLESS_CHECK);
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 7, "{}", run.stderr);
    assert!(
        run.stdout.contains("-:0-0 error - link failed"),
        "{}",
        run.stdout
    );
    assert_eq!(read(&file), original, "the file was not restored");
}

#[test]
fn check_without_paths_exits_two() {
    let run = codec(&["check"]);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("no paths given"), "{}", run.stderr);
}

#[test]
fn check_ignores_javac_summary_and_help_lines() {
    let dir = TempDir::new("check-javac-summary");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"printf 'src/a.rs:2:5: error[E0308]: mismatched\\n'; printf '    expected u32\\n'; printf '1 error\\n'; printf 'src/a.rs:3:1: help: try this\\n'\"\n",
    );
    dir.write("src/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "src/a.rs"], &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout.lines().count(), 1, "{}", run.stdout);
    assert!(
        run.stdout
            .starts_with("src/a.rs:2-2 error E0308 mismatched expected u32"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("1 error"), "{}", run.stdout);
}

#[test]
fn check_quotes_a_path_with_a_space() {
    let dir = TempDir::new("check-space-path");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"printf '%s:1:1: error: boom\\n' {file}\"\n",
    );
    dir.write("with space/a.rs", "fn main() {}\n");

    let run = codec_in(&["check", "with space/a.rs"], &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("with space/a.rs:1-1 error - boom"),
        "{}",
        run.stdout
    );
}

#[test]
fn check_directory_argument_finds_the_config() {
    let dir = generic_check_project("check-directory");

    let run = codec_in(&["check", "src"], &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "src/a.rs:2-2 error - boom\n");
}

fn refs_run(target: &str, root: &Path) -> Run {
    codec(&[
        "refs",
        target,
        "--root",
        root.to_str().expect("utf-8 temp path"),
    ])
}

fn refs_target(path: &Path, symbol: &str) -> String {
    format!("{}::{symbol}", path.display())
}

/// Ref rows are the non-`!` lines; the summary lines start with `!`.
fn refs_rows(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter(|line| !line.starts_with('!'))
        .collect()
}

fn refs_count(rows: &[&str], label: &str) -> usize {
    rows.iter().filter(|row| row.ends_with(label)).count()
}

#[test]
fn refs_finds_same_file_calls_exactly() {
    let dir = TempDir::new("refs-exact");
    let file = dir.write(
        "a.rs",
        "fn helper(x: i32) -> i32 { x }\n\nfn caller() {\n    helper(1);\n    helper(2);\n}\n",
    );

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(rows[0].contains("a.rs::caller:4 "), "{}", run.stdout);
    assert!(rows[1].contains("a.rs::caller:5 "), "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" exact")),
        "{}",
        run.stdout
    );
    // The declaration's own name is not a reference site.
    assert!(
        rows.iter().all(|row| !row.contains("::helper:")),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_marks_shadowed_binding_as_guess() {
    let dir = TempDir::new("refs-shadow");
    let file = dir.write(
        "a.rs",
        "fn helper(x: i32) -> i32 { x }\n\nfn caller() {\n    helper(1);\n    helper(2);\n    let helper = |x: i32| x;\n    helper(4);\n}\n",
    );

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    let exact: Vec<&&str> = rows.iter().filter(|row| row.ends_with(" exact")).collect();
    assert_eq!(exact.len(), 2, "{}", run.stdout);
    assert!(exact[0].contains("::caller:4 "), "{}", run.stdout);
    assert!(exact[1].contains("::caller:5 "), "{}", run.stdout);
    let shadowed = rows
        .iter()
        .find(|row| row.contains("::caller:7 "))
        .expect("shadowed call row");
    assert!(shadowed.ends_with(" guess"), "{}", run.stdout);
}

#[test]
fn refs_marks_cross_file_as_guess() {
    let dir = TempDir::new("refs-cross-file");
    let target_file = dir.write("a.rs", "pub fn helper() -> i32 { 1 }\n");
    dir.write("b.rs", "fn caller() { helper(); }\n");

    let run = refs_run(&refs_target(&target_file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("b.rs::caller:1 "), "{}", run.stdout);
    assert!(rows[0].ends_with(" guess"), "{}", run.stdout);
}

#[test]
fn refs_marks_methods_as_guess() {
    let dir = TempDir::new("refs-method");
    let file = dir.write(
        "method.rs",
        "struct Thing;\n\nimpl Thing {\n    fn helper(&self) {}\n    fn caller(&self) { self.helper(); }\n}\n",
    );

    let run = refs_run(&refs_target(&file, "Thing.helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("::Thing.caller:5 "), "{}", run.stdout);
    assert!(rows[0].ends_with(" guess"), "{}", run.stdout);
}

#[test]
fn refs_finds_types_exactly() {
    let dir = TempDir::new("refs-types");
    let file = dir.write(
        "types.rs",
        "struct Point { x: f64 }\n\nimpl Point {\n    fn origin() -> Point {\n        Point { x: 0.0 }\n    }\n}\n\nfn make() -> Point {\n    Point { x: 1.0 }\n}\n",
    );

    // `Point` resolves to both the struct and its impl. The line hint picks the
    // declaration.
    let run = refs_run(&refs_target(&file, "Point:1"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 5, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" exact")),
        "{}",
        run.stdout
    );
    assert!(
        rows.iter().any(|row| row.contains("::Point.origin:")),
        "{}",
        run.stdout
    );
    assert!(
        rows.iter().any(|row| row.contains("::make:")),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_import_makes_same_file_guess() {
    let dir = TempDir::new("refs-import");
    let file = dir.write(
        "import.rs",
        "use crate::helper;\n\nfn helper() {}\n\nfn caller() {\n    helper();\n}\n",
    );

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with(" guess"), "{}", run.stdout);
    assert!(
        rows.iter().all(|row| !row.contains("::helper:")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("!refs: 0 exact, 1 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_java_type_is_exact_and_method_is_guess() {
    let dir = TempDir::new("refs-java");
    let file = dir.write(
        "App.java",
        "public class App {\n    public void helper() {}\n\n    public void caller() {\n        App app = new App();\n        helper();\n    }\n}\n",
    );

    let types = refs_run(&refs_target(&file, "App"), &dir.path);
    assert_eq!(types.code, 0, "{}", types.stderr);
    let type_rows = refs_rows(&types.stdout);
    assert_eq!(type_rows.len(), 2, "{}", types.stdout);
    assert!(
        type_rows.iter().all(|row| row.ends_with(" exact")),
        "{}",
        types.stdout
    );

    let methods = refs_run(&refs_target(&file, "App.helper"), &dir.path);
    assert_eq!(methods.code, 0, "{}", methods.stderr);
    let method_rows = refs_rows(&methods.stdout);
    assert_eq!(method_rows.len(), 1, "{}", methods.stdout);
    assert!(method_rows[0].ends_with(" guess"), "{}", methods.stdout);
}

#[test]
fn refs_ignores_names_in_comments_and_strings() {
    let dir = TempDir::new("refs-comments");
    let file = dir.write(
        "a.rs",
        "fn helper() {}\n\nfn caller() {\n    // helper is mentioned here\n    let _s = \"helper\";\n}\n",
    );

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(refs_rows(&run.stdout).is_empty(), "{}", run.stdout);
    assert!(
        run.stdout.contains("!refs: 0 exact, 0 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_zero_results_prints_summary() {
    let dir = TempDir::new("refs-zero");
    let file = dir.write("a.rs", "fn helper() {}\n");

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(refs_rows(&run.stdout).is_empty(), "{}", run.stdout);
    assert!(
        run.stdout.contains("!refs: 0 exact, 0 guess"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(
            "!syntax-only: exact means one same-file, unqualified declaration with no shadowing or import; everything else is guess"
        ),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_ambiguous_target_exits_one() {
    let dir = TempDir::new("refs-ambiguous");
    let file = dir.write(
        "amb.rs",
        "mod a { pub fn run() {} }\nmod b { pub fn run() {} }\n",
    );

    let run = refs_run(&refs_target(&file, "run"), &dir.path);

    assert_eq!(run.code, 1);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("ambiguous"), "{}", run.stderr);
    assert!(run.stderr.contains("a.run"), "{}", run.stderr);
    assert!(run.stderr.contains("b.run"), "{}", run.stderr);
}

#[test]
fn refs_missing_target_exits_one() {
    let dir = TempDir::new("refs-missing");
    let file = dir.write("a.rs", "fn helper() {}\n");

    let run = refs_run(&refs_target(&file, "nope"), &dir.path);

    assert_eq!(run.code, 1);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("symbol not found"), "{}", run.stderr);
    assert!(run.stderr.contains("helper"), "{}", run.stderr);
}

#[test]
fn refs_broken_target_exits_three() {
    let dir = TempDir::new("refs-broken-target");
    let file = dir.write("broken.rs", "fn helper( {\n");

    let run = refs_run(&refs_target(&file, "helper"), &dir.path);

    assert_eq!(run.code, 3);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("syntax error"), "{}", run.stderr);
}

#[test]
fn refs_broken_scanned_file_is_marked() {
    let dir = TempDir::new("refs-broken-scan");
    let target_file = dir.write("a.rs", "fn helper() {}\nfn caller() { helper(); }\n");
    dir.write("broken.rs", "fn helper( {\n");

    let run = refs_run(&refs_target(&target_file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with(" exact"), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("!errors: 1 file(s) with syntax errors; references there may be missing"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_limits_the_scan_to_the_target_language() {
    let dir = TempDir::new("refs-language");
    let target_file = dir.write("a.rs", "fn helper() {}\nfn caller() { helper(); }\n");
    dir.write(
        "B.java",
        "public class B {\n    void helper() {}\n    void caller() { helper(); }\n}\n",
    );

    let run = refs_run(&refs_target(&target_file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!run.stdout.contains("B.java"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!refs: 1 exact, 0 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_is_deterministic() {
    let dir = TempDir::new("refs-deterministic");
    let target_file = dir.write("a.rs", "fn helper() {}\nfn caller() { helper(); }\n");
    dir.write("b.rs", "fn other() { helper(); }\n");

    let first = refs_run(&refs_target(&target_file, "helper"), &dir.path);
    let second = refs_run(&refs_target(&target_file, "helper"), &dir.path);

    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert_eq!(first.stdout, second.stdout);
}

#[test]
fn refs_root_accepts_a_single_file() {
    let dir = TempDir::new("refs-single-root");
    let file = dir.write("a.rs", "fn helper() {}\nfn caller() { helper(); }\n");

    let run = refs_run(&refs_target(&file, "helper"), &file);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("!refs: 1 exact, 0 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_summary_matches_rows() {
    let dir = TempDir::new("refs-summary");
    let target_file = dir.write("a.rs", "fn helper() {}\nfn caller() { helper(); }\n");
    dir.write("b.rs", "fn other() { helper(); }\n");

    let run = refs_run(&refs_target(&target_file, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    let exact = refs_count(&rows, " exact");
    let guess = refs_count(&rows, " guess");
    assert_eq!(exact, 1, "{}", run.stdout);
    assert_eq!(guess, 1, "{}", run.stdout);
    assert_eq!(exact + guess, rows.len(), "{}", run.stdout);
    assert!(
        run.stdout
            .contains(&format!("!refs: {exact} exact, {guess} guess")),
        "{}",
        run.stdout
    );
}

fn graph_run(command: &str, target: &str, root: &Path, depth: Option<usize>) -> Run {
    let root = root.to_str().expect("utf-8 temp path");
    let depth = depth.map(|d| d.to_string());
    let mut args = vec![command, target, "--root", root];
    if let Some(depth) = &depth {
        args.push("--depth");
        args.push(depth);
    }
    codec(&args)
}

/// Graph rows are the non-`!` lines; the summary lines start with `!`.
fn graph_rows(stdout: &str) -> Vec<&str> {
    stdout
        .lines()
        .filter(|line| !line.starts_with('!'))
        .collect()
}

const SYNTAX_ONLY: &str = "!syntax-only: call edges are approximate; overloads, trait or interface dispatch, function pointers, inheritance, and macros can break them";

#[test]
fn callers_lists_direct_callers() {
    let dir = TempDir::new("callers-direct");
    let file = dir.write(
        "a.rs",
        "fn helper(x: i32) -> i32 { x }\n\nfn run() {\n    helper(1);\n}\n\nfn caller() {\n    helper(2);\n}\n",
    );

    let run = graph_run("callers", &refs_target(&file, "helper"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(rows[0].contains("a.rs::run:4 "), "{}", run.stdout);
    assert!(rows[1].contains("a.rs::caller:8 "), "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" exact")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("!callers: 2 exact, 0 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn callers_depth_two_adds_indirect_callers() {
    let dir = TempDir::new("callers-depth");
    let file = dir.write(
        "a.rs",
        "fn helper() {}\nfn run() { helper(); }\nfn entry() { run(); }\n",
    );

    let direct = graph_run("callers", &refs_target(&file, "helper"), &dir.path, None);
    let indirect = graph_run("callers", &refs_target(&file, "helper"), &dir.path, Some(2));

    assert_eq!(direct.code, 0, "{}", direct.stderr);
    assert_eq!(indirect.code, 0, "{}", indirect.stderr);
    assert!(direct.stdout.contains("::run:2 "), "{}", direct.stdout);
    assert!(!direct.stdout.contains("::entry:3 "), "{}", direct.stdout);
    assert!(indirect.stdout.contains("::run:2 "), "{}", indirect.stdout);
    assert!(
        indirect.stdout.contains(&format!("  {}", file.display()))
            && indirect.stdout.contains("::entry:3 "),
        "{}",
        indirect.stdout
    );
    assert!(
        indirect.stdout.contains("!callers: 2 exact, 0 guess"),
        "{}",
        indirect.stdout
    );
}

#[test]
fn callers_marks_shadowed_call_as_guess() {
    let dir = TempDir::new("callers-shadow");
    let file = dir.write(
        "a.rs",
        "fn helper(x: i32) -> i32 { x }\n\nfn caller() {\n    helper(1);\n    helper(2);\n    let helper = |x: i32| x;\n    helper(4);\n}\n",
    );

    let run = graph_run("callers", &refs_target(&file, "helper"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 3, "{}", run.stdout);
    let shadowed = rows
        .iter()
        .find(|row| row.contains("::caller:7 "))
        .expect("shadowed call row");
    assert!(shadowed.ends_with(" guess"), "{}", run.stdout);
    assert!(
        rows.iter().filter(|row| row.ends_with(" exact")).count() == 2,
        "{}",
        run.stdout
    );
    // The `let helper` binding site is not a reference.
    assert!(
        rows.iter().all(|row| !row.contains("::caller:6 ")),
        "{}",
        run.stdout
    );
}

#[test]
fn callers_cycle_terminates() {
    let dir = TempDir::new("callers-cycle");
    let file = dir.write("a.rs", "fn a() { b(); }\nfn b() { a(); }\n");

    let run = graph_run("callers", &refs_target(&file, "a"), &dir.path, Some(3));

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    let mut unique: Vec<&str> = rows.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), rows.len(), "{}", run.stdout);
}

/// A Java file where a target named `of` shares its name with JDK factories
/// and with a method on another type: the receiver-blind call graph answers
/// for all of them, so rows must stay separable (issue #20).
const RECEIVER_FIXTURE: &str = "\
class PostingPlan {
    static PostingPlan of(String s) { return null; }
    static void self() {
        of(\"x\");
        PostingPlan.of(\"x\");
    }
}
class Other {
    static Other of(String s) { return null; }
}
class App {
    static void run() {
        PostingPlan.of(\"a\");
        PostingPlan.of(\"b\");
        Other.of(\"c\");
        List.of(1);
        Map.of();
        Optional.of(1);
    }
}
";

#[test]
fn callers_rows_carry_the_receiver_and_are_separable() {
    let dir = TempDir::new("callers-receiver");
    let file = dir.write("Repo.java", RECEIVER_FIXTURE);

    let run = graph_run(
        "callers",
        &refs_target(&file, "PostingPlan.of"),
        &dir.path,
        None,
    );

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 8, "{}", run.stdout);
    assert_eq!(
        rows.iter()
            .filter(|row| row.contains(" on PostingPlan"))
            .count(),
        3,
        "{}",
        run.stdout
    );
    for receiver in ["Other", "List", "Map", "Optional"] {
        assert!(
            rows.iter()
                .any(|row| row.contains(&format!(" on {receiver}"))),
            "missing receiver {receiver}:\n{}",
            run.stdout
        );
    }
    assert_eq!(
        rows.iter().filter(|row| !row.contains(" on ")).count(),
        1,
        "the unqualified call must stay distinguishable:\n{}",
        run.stdout
    );
    assert!(run.stdout.contains("receivers:"), "{}", run.stdout);
    assert!(run.stdout.contains("PostingPlan 3"), "{}", run.stdout);
}

#[test]
fn callers_receiver_filter_reproduces_a_receiver_exact_query() {
    let dir = TempDir::new("callers-receiver-filter");
    let file = dir.write("Repo.java", RECEIVER_FIXTURE);

    let run = codec(&[
        "callers",
        &refs_target(&file, "PostingPlan.of"),
        "--root",
        dir.path.to_str().expect("utf-8 temp path"),
        "--receiver",
        "PostingPlan",
    ]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 3, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.contains(" on PostingPlan")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("5 dropped by --receiver PostingPlan"),
        "{}",
        run.stdout
    );

    // The receiver-exact structural query agrees with the filter.
    let found = codec(&[
        "find",
        "PostingPlan.of($$$A)",
        "--in",
        dir.path.to_str().expect("utf-8 temp path"),
        "--lang",
        "java",
    ]);
    assert_eq!(found.code, 0, "{}", found.stderr);
    assert_eq!(
        found
            .stdout
            .lines()
            .filter(|line| line.contains("::"))
            .count(),
        rows.len(),
        "find and --receiver disagree:\nfind:\n{}\ncallers:\n{}",
        found.stdout,
        run.stdout
    );
}

#[test]
fn callers_rejects_an_empty_receiver() {
    let dir = TempDir::new("callers-empty-receiver");
    let file = dir.write("Repo.java", RECEIVER_FIXTURE);

    let run = codec(&[
        "callers",
        &refs_target(&file, "PostingPlan.of"),
        "--root",
        dir.path.to_str().expect("utf-8 temp path"),
        "--receiver",
        "",
    ]);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("--receiver"), "{}", run.stderr);
}

#[test]
fn callees_lists_calls_inside_the_target() {
    let dir = TempDir::new("callees-direct");
    let file = dir.write(
        "a.rs",
        "struct Thing;\n\nimpl Thing {\n    fn make() -> Thing { Thing }\n}\n\nfn helper() -> i32 { 1 }\n\nfn run() {\n    helper();\n    Thing::make();\n}\n",
    );

    let run = graph_run("callees", &refs_target(&file, "run"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    let helper = rows
        .iter()
        .find(|row| row.contains("::run:10 "))
        .expect("helper row");
    assert!(
        helper.contains(&format!(" exact -> {}::helper:", file.display())),
        "{}",
        run.stdout
    );
    let make = rows
        .iter()
        .find(|row| row.contains("::run:11 "))
        .expect("make row");
    assert!(make.contains(" guess -> "), "{}", run.stdout);
    assert!(make.contains("::Thing.make:"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!callees: 1 exact, 1 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn callees_depth_two_follows_same_file_callees() {
    let dir = TempDir::new("callees-depth");
    let file = dir.write(
        "a.rs",
        "fn leaf() {}\nfn middle() { leaf(); }\nfn run() { middle(); }\n",
    );

    let direct = graph_run("callees", &refs_target(&file, "run"), &dir.path, None);
    let indirect = graph_run("callees", &refs_target(&file, "run"), &dir.path, Some(2));

    assert_eq!(direct.code, 0, "{}", direct.stderr);
    assert_eq!(indirect.code, 0, "{}", indirect.stderr);
    assert!(direct.stdout.contains("::middle:"), "{}", direct.stdout);
    assert!(!direct.stdout.contains("::leaf:"), "{}", direct.stdout);
    assert!(indirect.stdout.contains("::middle:"), "{}", indirect.stdout);
    assert!(
        indirect
            .stdout
            .contains(&format!("  {}::middle:2 ", file.display())),
        "{}",
        indirect.stdout
    );
    assert!(
        indirect
            .stdout
            .contains(&format!("-> {}::leaf:", file.display())),
        "{}",
        indirect.stdout
    );
    assert!(
        indirect.stdout.contains("!callees: 2 exact, 0 guess"),
        "{}",
        indirect.stdout
    );
}

#[test]
fn callees_cross_file_is_bare_name_guess() {
    let dir = TempDir::new("callees-cross-file");
    let file = dir.write("a.rs", "fn run() { helper(); }\n");
    dir.write("b.rs", "fn helper() {}\n");

    let run = graph_run("callees", &refs_target(&file, "run"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with(" guess -> helper"), "{}", run.stdout);
    assert!(!run.stdout.contains("b.rs"), "{}", run.stdout);
    assert!(!run.stdout.contains("::helper:"), "{}", run.stdout);
}

#[test]
fn callees_with_no_calls_prints_summary() {
    let dir = TempDir::new("callees-empty");
    let file = dir.write("a.rs", "fn quiet() {}\n");

    let run = graph_run("callees", &refs_target(&file, "quiet"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(graph_rows(&run.stdout).is_empty(), "{}", run.stdout);
    assert!(
        run.stdout.contains("!callees: 0 exact, 0 guess"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains(SYNTAX_ONLY), "{}", run.stdout);
}

#[test]
fn callers_and_callees_state_the_syntax_only_limit() {
    let dir = TempDir::new("graph-syntax-only");
    let file = dir.write("a.rs", "fn helper() {}\nfn run() { helper(); }\n");

    let callers = graph_run("callers", &refs_target(&file, "helper"), &dir.path, None);
    let callees = graph_run("callees", &refs_target(&file, "run"), &dir.path, None);

    assert_eq!(callers.code, 0, "{}", callers.stderr);
    assert_eq!(callees.code, 0, "{}", callees.stderr);
    assert!(callers.stdout.contains(SYNTAX_ONLY), "{}", callers.stdout);
    assert!(callees.stdout.contains(SYNTAX_ONLY), "{}", callees.stdout);
}

#[test]
fn callers_depth_zero_exits_two() {
    let dir = TempDir::new("callers-depth-zero");
    let file = dir.write("a.rs", "fn helper() {}\n");

    let run = graph_run("callers", &refs_target(&file, "helper"), &dir.path, Some(0));

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("depth"), "{}", run.stderr);
}

#[test]
fn callers_root_missing_exits_one() {
    let dir = TempDir::new("callers-root-missing");
    let file = dir.write("a.rs", "fn helper() {}\n");
    let missing = dir.path.join("nope");

    let run = graph_run("callers", &refs_target(&file, "helper"), &missing, None);

    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(run.stderr.contains("no such path"), "{}", run.stderr);
}

#[test]
fn callers_and_callees_are_deterministic() {
    let dir = TempDir::new("graph-deterministic");
    let file = dir.write(
        "a.rs",
        "fn helper() {}\nfn middle() { helper(); }\nfn entry() { middle(); }\n",
    );
    dir.write("b.rs", "fn other() { helper(); }\n");

    for command in ["callers", "callees"] {
        let first = graph_run(command, &refs_target(&file, "middle"), &dir.path, Some(2));
        let second = graph_run(command, &refs_target(&file, "middle"), &dir.path, Some(2));
        assert_eq!(first.code, 0, "{}", first.stderr);
        assert_eq!(second.code, 0, "{}", second.stderr);
        assert_eq!(first.stdout, second.stdout, "{command} output differed");
    }
}

#[test]
fn callees_does_not_include_calls_outside_the_target() {
    let dir = TempDir::new("callees-scope");
    let file = dir.write(
        "a.rs",
        "fn helper() {}\nfn run() { helper(); }\nfn sibling() { helper(); }\n",
    );

    let run = graph_run("callees", &refs_target(&file, "run"), &dir.path, None);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = graph_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("::run:2 "), "{}", run.stdout);
    assert!(!run.stdout.contains("::sibling:"), "{}", run.stdout);
}

#[test]
fn refs_excludes_binding_sites_and_enclosing_shadowing() {
    let dir = TempDir::new("refs-shadow-scopes");
    let file = dir.write(
        "shadow.rs",
        "struct Thing;\nstruct Wrapper;\n\nimpl<Thing> Wrapper {\n    fn get(&self) -> Option<Thing> { None }\n}\n\nfn helper() {}\n\nfn local() {\n    let helper = || {};\n    helper();\n    struct Thing;\n    let _: Thing = Thing;\n}\n",
    );

    let thing = codec(&[
        "refs",
        &format!("{}::Thing", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(thing.code, 0, "{}", thing.stderr);
    assert!(
        thing.stdout.contains("::Wrapper.get:5") && thing.stdout.contains("guess"),
        "{}",
        thing.stdout
    );
    assert!(
        !thing.stdout.contains("::Wrapper.get:4"),
        "the impl's generic parameter is a binding, not a reference:\n{}",
        thing.stdout
    );
    assert!(
        !thing.stdout.contains("::local:12"),
        "the local struct declaration is not a reference:\n{}",
        thing.stdout
    );

    let helper = codec(&[
        "refs",
        &format!("{}::helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(helper.code, 0, "{}", helper.stderr);
    assert!(
        helper.stdout.contains("::local:12") && helper.stdout.contains("guess"),
        "{}",
        helper.stdout
    );
    assert_eq!(
        helper
            .stdout
            .lines()
            .filter(|line| line.contains("::local:"))
            .count(),
        1,
        "the `let helper` binding must not be a row:\n{}",
        helper.stdout
    );
}

#[test]
fn refs_qualified_path_is_guess_even_when_the_name_is_local() {
    let dir = TempDir::new("refs-qualified");
    dir.write("other.rs", "pub struct Thing;\n");
    let file = dir.write(
        "a.rs",
        "pub struct Thing;\nfn local(_: Thing) {}\nfn qualified(_: other::Thing) {}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::Thing", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(rows[0].ends_with("exact"), "{}", run.stdout);
    assert!(rows[1].ends_with("guess"), "{}", run.stdout);
}

#[test]
fn refs_macro_token_is_guess() {
    let dir = TempDir::new("refs-macro");
    let file = dir.write(
        "m.rs",
        "pub fn helper() {}\nfn direct() { helper(); }\nfn mac() { m!(helper); }\nmacro_rules! m { ($x:ident) => {}; }\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(rows[0].ends_with("exact"), "{}", run.stdout);
    assert!(rows[1].ends_with("guess"), "{}", run.stdout);
}

#[test]
fn refs_member_accesses_are_never_exact() {
    let dir = TempDir::new("refs-member");
    let file = dir.write(
        "member.rs",
        "fn helper() {}\nfn methodish(v: Vec<i32>) { v.helper(); }\nstruct S { other: i32 }\nfn fieldish(s: S) { let _ = s.helper; }\nfn literal() -> S { S { helper: 1 } }\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::helper:1", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 3, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with("guess")),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_hoisted_local_item_shadows_before_its_line() {
    let dir = TempDir::new("refs-hoisted");
    let file = dir.write(
        "hoisted.rs",
        "fn helper() -> i32 { 1 }\nfn caller() -> i32 {\n    let x = helper();\n    fn helper() -> i32 { 2 }\n    x\n}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with("guess"), "{}", run.stdout);
}

#[test]
fn refs_attributes_and_extern_crates_are_not_rows() {
    let dir = TempDir::new("refs-attributes");
    let file = dir.write(
        "attrs.rs",
        "extern crate helper;\n#[helper]\nfn helper() {}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("!refs: 0 exact, 0 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_attributes_a_call_to_the_right_java_declarator() {
    let dir = TempDir::new("refs-declarator");
    let file = dir.write(
        "F.java",
        "class F {\n    static int helper() { return 1; }\n    int a = helper(), b = 1;\n}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::F.helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("::F.a:"), "{}", run.stdout);
    assert!(!run.stdout.contains("::F.b:"), "{}", run.stdout);
}

#[test]
fn refs_enum_pattern_and_unit_struct_are_guesses() {
    let dir = TempDir::new("refs-patterns");
    let file = dir.write(
        "patterns.rs",
        "enum Thing { A }\nstruct Other;\nfn f(t: Thing) -> Other {\n    match t {\n        Thing::A => {}\n    }\n    let _ = Other;\n    Other\n}\n",
    );
    let enum_run = codec(&[
        "refs",
        &format!("{}::Thing", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(enum_run.code, 0, "{}", enum_run.stderr);
    let rows: Vec<&str> = enum_run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 2, "{}", enum_run.stdout);
    assert!(
        rows.iter().any(|row| row.ends_with("exact")),
        "{}",
        enum_run.stdout
    );
    assert!(
        rows.iter().any(|row| row.ends_with("guess")),
        "{}",
        enum_run.stdout
    );

    let struct_run = codec(&[
        "refs",
        &format!("{}::Other", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(struct_run.code, 0, "{}", struct_run.stderr);
    let rows: Vec<&str> = struct_run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 3, "{}", struct_run.stdout);
    assert_eq!(
        rows.iter().filter(|row| row.ends_with("exact")).count(),
        1,
        "{}",
        struct_run.stdout
    );
    assert_eq!(
        rows.iter().filter(|row| row.ends_with("guess")).count(),
        2,
        "{}",
        struct_run.stdout
    );
}

#[test]
fn callees_resolves_a_java_constructor_to_the_class() {
    let dir = TempDir::new("callees-ctor");
    let file = dir.write(
        "App.java",
        "class App {\n    App() {}\n    static App make() { return new App(); }\n}\n",
    );
    let run = codec(&[
        "callees",
        &format!("{}::App.make", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let row = run
        .stdout
        .lines()
        .find(|line| line.contains("-> "))
        .expect("a callee row");
    assert!(row.contains("::App:1"), "{}", run.stdout);
    assert!(row.contains(" exact -> "), "{}", run.stdout);
}

#[test]
fn graph_wrong_language_root_exits_two() {
    let dir = TempDir::new("graph-wrong-root");
    let rust = dir.write("a.rs", "fn helper() {}\n");
    let java = dir.write("B.java", "class B {}\n");
    let run = codec(&[
        "refs",
        &format!("{}::helper", rust.display()),
        "--root",
        &java.display().to_string(),
    ]);
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("is java, not rust"), "{}", run.stderr);
}

#[test]
fn callees_with_an_empty_root_does_not_print_files_zero() {
    let dir = TempDir::new("callees-empty-root");
    let file = dir.write(
        "a.rs",
        "fn helper() -> i32 { 1 }\nfn target() -> i32 { helper() }\n",
    );
    let empty = dir.path.join("empty");
    std::fs::create_dir_all(&empty).expect("empty root");
    let run = codec(&[
        "callees",
        &format!("{}::target", file.display()),
        "--root",
        &empty.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("helper"), "{}", run.stdout);
    assert!(!run.stdout.contains("!files: 0"), "{}", run.stdout);
}

#[test]
fn refs_closure_parameter_patterns_are_bindings() {
    let dir = TempDir::new("refs-closure-patterns");
    let file = dir.write(
        "closures.rs",
        "fn helper() {}\nfn f() {\n    let a = |&helper| helper;\n    let b = |mut helper| helper;\n    let c = |(helper, _)| helper;\n}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::helper", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 3, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with("guess")),
        "{}",
        run.stdout
    );
}

#[test]
fn callees_resolves_a_generic_java_constructor() {
    let dir = TempDir::new("callees-generic-ctor");
    let file = dir.write(
        "Box.java",
        "class Box<T> {\n    Box() {}\n    static Box<String> make() { return new Box<String>(); }\n}\n",
    );
    let run = codec(&[
        "callees",
        &format!("{}::Box.make", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let row = run
        .stdout
        .lines()
        .find(|line| line.contains("-> "))
        .expect("a callee row");
    assert!(row.contains("::Box:1"), "{}", run.stdout);
    assert!(row.contains(" exact -> "), "{}", run.stdout);
}

#[test]
fn refs_java_pattern_binding_is_not_a_row() {
    let dir = TempDir::new("refs-java-pattern");
    let file = dir.write(
        "P.java",
        "class Thing {}\nclass P {\n    static int f(Object o) {\n        if (o instanceof String Thing) { return Thing.length(); }\n        return 0;\n    }\n}\n",
    );
    let run = codec(&[
        "refs",
        &format!("{}::Thing", file.display()),
        "--root",
        &dir.path.display().to_string(),
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with(&file.display().to_string()))
        .collect();
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with("guess"), "{}", run.stdout);
}

#[test]
fn find_declaration_pattern_carries_modifiers() {
    let run = codec(&[
        "find",
        "public class $C { $$$B }",
        "--in",
        "fixtures/Foo.java",
        "--lang",
        "java",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/Foo.java::Foo:"),
        "{}",
        run.stdout
    );
}

#[test]
fn find_bare_declaration_zero_match_prints_modifier_hint() {
    let run = codec(&[
        "find",
        "class $C { $$$B }",
        "--in",
        "fixtures",
        "--lang",
        "java",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("!hint (java)"), "{}", run.stdout);
    assert!(run.stdout.contains("modifier"), "{}", run.stdout);
    assert!(
        run.stdout.contains("public class $C { $$$B }"),
        "{}",
        run.stdout
    );
}

#[test]
fn find_declaration_without_body_names_the_problem() {
    let run = codec(&["find", "class $C", "--in", "fixtures", "--lang", "java"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr
            .contains("body (`{ $$$B }`) or a terminating `;`"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("public class $C { $$$B }"),
        "{}",
        run.stderr
    );
}

#[test]
fn find_method_shape_without_body_names_the_problem() {
    let run = codec(&["find", "$T $M($$$A)", "--in", "fixtures", "--lang", "java"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr
            .contains("body (`{ $$$B }`) or a terminating `;`"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("public int $M($$$A) { $$$B }"),
        "{}",
        run.stderr
    );
}

#[test]
fn find_rust_visibility_hint() {
    let run = codec(&[
        "find",
        "struct $S { $$$B }",
        "--in",
        "fixtures",
        "--lang",
        "rust",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("!hint (rust)"), "{}", run.stdout);
    assert!(run.stdout.contains("pub struct"), "{}", run.stdout);
}

#[test]
fn find_non_declaration_zero_match_has_no_modifier_hint() {
    let run = codec(&["find", "zzz($A)", "--in", "fixtures/point.rs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
}

#[test]
fn init_writes_a_starter_for_detected_languages() {
    let dir = TempDir::new("init-both");
    dir.write("src/a.rs", "fn a() {}\n");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("(java, rust)"), "{}", run.stdout);
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("[rust]"), "{config}");
    assert!(config.contains("[java]"), "{config}");
    assert!(config.contains("cargo check"), "{config}");
    assert!(config.contains("javac -Xlint"), "{config}");
    assert!(
        config.contains("Every other command works without this file"),
        "{config}"
    );
}

#[test]
fn init_detects_only_the_languages_present() {
    let dir = TempDir::new("init-java");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("[java]"), "{config}");
    assert!(!config.contains("[rust]"), "{config}");
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let dir = TempDir::new("init-existing");
    dir.write("src/a.rs", "fn a() {}\n");
    let config_path = dir.write(".codec.toml", "old = true\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("already exists"), "{}", run.stderr);
    assert_eq!(read(&config_path), "old = true\n");

    let forced = codec(&["init", root, "--force"]);
    assert_eq!(forced.code, 0, "{}", forced.stderr);
    let config = read(&config_path);
    assert!(config.contains("[rust]"), "{config}");
    assert!(!config.contains("old = true"), "{config}");
}

#[test]
fn init_without_a_supported_language_writes_nothing() {
    let dir = TempDir::new("init-empty");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 1, "{}", run.stderr);
    assert!(run.stderr.contains("no supported files"), "{}", run.stderr);
    assert!(!dir.path.join(".codec.toml").exists());
}

#[test]
fn init_accepts_a_file_path() {
    let dir = TempDir::new("init-file");
    let file = dir.write("a.rs", "fn a() {}\n");

    let run = codec(&["init", file.to_str().expect("utf-8 path")]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(dir.path.join(".codec.toml").exists());
}

#[test]
fn init_generated_rust_config_runs_check() {
    if !cargo_available() {
        eprintln!("skipping: cargo is unavailable");
        return;
    }
    let dir = TempDir::new("init-rust-check");
    dir.write(
        "Cargo.toml",
        "[package]\nname = \"init_probe\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    dir.write("src/lib.rs", "pub fn a() {}\n");
    let root = dir.path.to_str().expect("utf-8 path");
    assert_eq!(codec(&["init", root]).code, 0);

    let run = codec_in(&["check", "src/lib.rs"], &dir.path);

    assert_eq!(
        run.code, 0,
        "stderr: {}\nstdout: {}",
        run.stderr, run.stdout
    );
    assert!(
        !run.stderr.contains("invalid .codec.toml"),
        "{}",
        run.stderr
    );
}

#[test]
fn init_generated_java_config_runs_check() {
    if Command::new("javac").arg("-version").output().is_err() {
        eprintln!("skipping: javac is unavailable");
        return;
    }
    let dir = TempDir::new("init-java-check");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");
    assert_eq!(codec(&["init", root]).code, 0);

    let run = codec_in(&["check", "A.java"], &dir.path);

    assert_eq!(
        run.code, 0,
        "stderr: {}\nstdout: {}",
        run.stderr, run.stdout
    );
    assert!(
        !run.stderr.contains("invalid .codec.toml"),
        "{}",
        run.stderr
    );
}

/// An executable stub script, so a build-tool `check` can run hermetically.
#[cfg(unix)]
fn write_executable(dir: &TempDir, name: &str, script: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.write(name, script);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    file
}

#[cfg(unix)]
#[test]
fn init_gradle_project_checks_with_the_build_tool() {
    let dir = TempDir::new("init-gradle");
    write_executable(&dir, "gradlew", "#!/bin/sh\nexit 0\n");
    dir.write("build.gradle.kts", "plugins {\n    java\n}\n");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("guess") && run.stdout.contains("edit them in"),
        "init output must state what is a guess and what to edit: {}",
        run.stdout
    );
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("./gradlew compileJava"), "{config}");
    assert!(!config.contains("javac"), "{config}");

    let check = codec_in(&["check", "A.java"], &dir.path);
    assert_eq!(check.code, 0, "{}", check.stderr);
    assert!(check.stdout.is_empty(), "{}", check.stdout);
}

#[cfg(unix)]
#[test]
fn init_maven_project_checks_with_the_build_tool() {
    let dir = TempDir::new("init-maven");
    write_executable(&dir, "mvnw", "#!/bin/sh\nexit 0\n");
    dir.write("pom.xml", "<project></project>\n");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("./mvnw -q compile"), "{config}");
    assert!(!config.contains("javac"), "{config}");

    let check = codec_in(&["check", "A.java"], &dir.path);
    assert_eq!(check.code, 0, "{}", check.stderr);
    assert!(check.stdout.is_empty(), "{}", check.stdout);
}

#[test]
fn init_without_a_build_tool_flags_the_classpath() {
    let dir = TempDir::new("init-javac-only");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("no build tool (javac fallback, needs -cp)"),
        "{}",
        run.stdout
    );
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("javac -Xlint"), "{config}");
    assert!(
        config.contains("-cp"),
        "the comment must name -cp: {config}"
    );
}

#[cfg(unix)]
#[test]
fn init_java_text_block_repository_survives_apply_verify() {
    let dir = TempDir::new("init-text-block");
    write_executable(&dir, "gradlew", "#!/bin/sh\nexit 0\n");
    dir.write("build.gradle.kts", "plugins {\n    java\n}\n");
    let file = dir.write(
        "Repo.java",
        "interface Repo {\n    @Query(\"\"\"\n            select 1\n            \"\"\")\n    int q();\n}\n",
    );
    let root = dir.path.to_str().expect("utf-8 path");
    assert_eq!(codec(&["init", root]).code, 0);

    let body = shown_body(&file, "Repo.q").replace("select 1", "select 2");
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "Repo.q",
        &symbol_hash(&file, "Repo.q"),
        Some(&body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--verify", "--no-fmt"], &yaml);

    assert_eq!(
        run.code, 0,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(run.stdout.contains("!verified"), "{}", run.stdout);
    assert_eq!(
        read(&file),
        "interface Repo {\n    @Query(\"\"\"\n            select 2\n            \"\"\")\n    int q();\n}\n"
    );
}

#[test]
fn init_prefers_the_configured_java_formatter_over_clang_format() {
    let dir = TempDir::new("init-gjf");
    dir.write("build.gradle.kts", "// formatted with googleJavaFormat()\n");
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let config = read(&dir.path.join(".codec.toml"));
    let format_line = config
        .lines()
        .find(|line| line.starts_with("format = "))
        .expect("format line");
    assert!(format_line.contains("google-java-format"), "{format_line}");
    assert!(!format_line.contains("clang-format"), "{format_line}");
}

#[test]
fn init_spotless_project_does_not_get_clang_format() {
    let dir = TempDir::new("init-spotless");
    dir.write(
        "build.gradle.kts",
        "id(\"com.diffplug.spotless\")\nspotless {\n    java {\n        removeUnusedImports()\n    }\n}\n",
    );
    dir.write("A.java", "class A {}\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let config = read(&dir.path.join(".codec.toml"));
    let format_line = config
        .lines()
        .find(|line| line.starts_with("format = "))
        .expect("format line");
    assert!(!format_line.contains("clang-format"), "{format_line}");
    assert!(config.contains("spotless"), "{config}");
}

#[test]
fn apply_verify_hints_at_import_resolution_errors() {
    let dir = TempDir::new("verify-hint");
    dir.write(
        ".codec.toml",
        "[rust]\ncheck = \"printf '%s:1:1: error: package com.example does not exist\\n' {file}\"\n",
    );
    let file = verify_target(&dir);
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "fn target() -> i32 {\n    2\n}\n";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify"], &yaml);

    assert_eq!(run.code, 7, "stdout: {}", run.stdout);
    assert!(run.stdout.contains("!hint"), "{}", run.stdout);
    assert!(run.stdout.contains(".codec.toml"), "{}", run.stdout);
    assert_eq!(read(&file), original, "the file was not restored");
}

#[test]
fn refs_java_states_the_per_language_rule() {
    let run = codec(&[
        "refs",
        "fixtures/Foo.java::Foo.total:14",
        "--root",
        "fixtures/Foo.java",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("!labels (java):"), "{}", run.stdout);
    assert!(
        run.stdout.contains("methods, fields, constructors"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("until a language server"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_rust_states_the_per_language_rule() {
    let run = codec(&[
        "refs",
        "fixtures/point.rs::Point.total",
        "--root",
        "fixtures/point.rs",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("!labels (rust):"), "{}", run.stdout);
    assert!(
        run.stdout.contains("top-level free functions"),
        "{}",
        run.stdout
    );
}

#[test]
fn outline_typescript_lists_class_and_interface_members() {
    let run = codec(&["outline", "fixtures/Point.ts"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("interface Shape:1-4"), "{}", run.stdout);
    assert!(run.stdout.contains("class Point:6-18"), "{}", run.stdout);
    assert!(run.stdout.contains("field x: number:7"), "{}", run.stdout);
    assert!(
        run.stdout.contains("method area(): number:15-17"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("fn parse(input: string): number:20-22"),
        "{}",
        run.stdout
    );
}

#[test]
fn show_typescript_resolves_method() {
    let run = codec(&["show", "fixtures/Point.ts::Point.area"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures/Point.ts::Point.area:15-17 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("this.x * this.y"), "{}", run.stdout);
}

#[test]
fn find_typescript_matches_a_call() {
    let run = codec(&["find", "Number($A)", "--in", "fixtures/Point.ts"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/Point.ts::parse:21 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("Number(input)"), "{}", run.stdout);
}

#[test]
fn outline_tsx_lists_the_component() {
    let run = codec(&["outline", "fixtures/App.tsx"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("fn App():3-6"), "{}", run.stdout);
}

#[test]
fn show_tsx_resolves_the_component() {
    let run = codec(&["show", "fixtures/App.tsx::App"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.starts_with("fixtures/App.tsx::App:3-6 @"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("<div className=\"app\">"),
        "{}",
        run.stdout
    );
}

#[test]
fn find_tsx_matches_a_new_expression() {
    let run = codec(&["find", "new Point($$$A)", "--in", "fixtures/App.tsx"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/App.tsx::App:4 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("new Point(1, 2)"), "{}", run.stdout);
}

#[test]
fn outline_javascript_lists_functions_and_classes() {
    let run = codec(&["outline", "fixtures/tool.js"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("fn greet(name):1-3"), "{}", run.stdout);
    assert!(run.stdout.contains("class Counter:7-16"), "{}", run.stdout);
    assert!(
        run.stdout.contains("method increment():12-15"),
        "{}",
        run.stdout
    );
}

#[test]
fn show_javascript_resolves_a_method() {
    let run = codec(&["show", "fixtures/tool.js::Counter.increment"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures/tool.js::Counter.increment:12-15 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("this.count += 1"), "{}", run.stdout);
}

#[test]
fn find_javascript_matches_a_return() {
    let run = codec(&["find", "return $A;", "--in", "fixtures/tool.js"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows: Vec<&str> = run
        .stdout
        .lines()
        .filter(|line| line.starts_with("fixtures/"))
        .collect();
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(
        rows.iter().any(|row| row.contains("tool.js::greet:2 ")),
        "{}",
        run.stdout
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("tool.js::Counter.increment:14 ")),
        "{}",
        run.stdout
    );
}

#[test]
fn outline_go_uses_receiver_symbols() {
    let run = codec(&["outline", "fixtures/point.go", "--pretty"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("[Point.Area]"), "{}", run.stdout);
    assert!(run.stdout.contains("fn Parse"), "{}", run.stdout);
}

#[test]
fn show_go_resolves_a_receiver_method() {
    let run = codec(&["show", "fixtures/point.go::Point.Area"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures/point.go::Point.Area:10-12 @"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("p.X * p.Y"), "{}", run.stdout);
}

#[test]
fn find_go_matches_a_call() {
    let run = codec(&["find", "fmt.Sscanf($$$A)", "--in", "fixtures/point.go"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("fixtures/point.go::Parse:20 @"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("fmt.Sscanf(input, \"%d,%d\", &p.X, &p.Y)"),
        "{}",
        run.stdout
    );
}

#[test]
fn tree_lists_a_mixed_language_directory() {
    let run = codec(&["tree", "fixtures"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("fixtures @ 7 files, 44 decls, 2 errors"),
        "{}",
        run.stdout
    );
    for file in [
        "App.tsx (1 decl)",
        "Foo.java (9 decls)",
        "Point.ts (9 decls)",
        "broken.rs (1 decl, !2)",
        "point.go (6 decls)",
        "point.rs (13 decls)",
        "tool.js (5 decls)",
    ] {
        assert!(run.stdout.contains(file), "missing {file}:\n{}", run.stdout);
    }
}

#[test]
fn langs_lists_capabilities() {
    let run = codec(&["langs"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let typescript = run
        .stdout
        .lines()
        .find(|line| line.starts_with("typescript:"))
        .expect("typescript row");
    assert!(
        typescript.contains("inspect,find,apply,refs"),
        "{}",
        typescript
    );
    let javascript = run
        .stdout
        .lines()
        .find(|line| line.starts_with("javascript:"))
        .expect("javascript row");
    assert!(!javascript.contains("apply"), "{}", javascript);
    let java = run
        .stdout
        .lines()
        .find(|line| line.starts_with("java:"))
        .expect("java row");
    assert!(java.contains("apply"), "{}", java);
}

#[test]
fn callers_rejects_a_language_without_calls() {
    let run = graph_run(
        "callers",
        "fixtures/point.go::Point.Area",
        Path::new("fixtures"),
        None,
    );
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(
        run.stderr.contains("missing capability: calls"),
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("go"), "{}", run.stderr);
    assert!(run.stderr.contains("codec refs"), "{}", run.stderr);
}

#[test]
fn apply_rejects_a_language_without_apply() {
    let dir = TempDir::new("apply-javascript");
    let file = dir.copy("fixtures/tool.js");
    let hash = symbol_hash(&file, "greet");
    let original =
        std::fs::read_to_string(Path::new(ROOT).join("fixtures/tool.js")).expect("read fixture");

    let ops = [op_yaml(
        "replace",
        &file,
        "greet",
        &hash,
        Some("function greet(name) {\n  return `hi ${name}`;\n}"),
        None,
    )];
    let run = codec_stdin(&["apply", "--no-fmt"], &transaction(&ops));

    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        run.stderr.contains("apply is not supported for javascript"),
        "{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("missing capability: apply"),
        "{}",
        run.stderr
    );
    assert_eq!(read(&file), original, "the file must not change");
}

/// A TypeScript fixture with the shapes the edit path must handle: a decorated
/// Angular component, `signal()` fields, an interface, and a generic function.
const TS_COMPONENT: &str = include_str!("fixtures/panel.component.ts");

#[test]
fn apply_replaces_a_typescript_method_and_keeps_a_template_literal_verbatim() {
    let dir = TempDir::new("apply-typescript-replace");
    let file = dir.write("panel.component.ts", TS_COMPONENT);
    let hash = symbol_hash(&file, "PanelComponent.track");
    let body = "track(_index: number, row: PanelRow): number {\n    const text = `row ${row.id}\n  stays  exactly here`;\n    return text.length;\n  }";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "PanelComponent.track",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = TS_COMPONENT.replace(
        "  track(_index: number, row: PanelRow): number {\n    return row.id;\n  }",
        "  track(_index: number, row: PanelRow): number {\n    const text = `row ${row.id}\n  stays  exactly here`;\n    return text.length;\n  }",
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_inserts_a_typescript_field_with_two_space_indentation() {
    let dir = TempDir::new("apply-typescript-insert");
    let file = dir.write("panel.component.ts", TS_COMPONENT);
    let hash = symbol_hash(&file, "PanelComponent.rows");
    let yaml = transaction(&[op_yaml(
        "insert_after",
        &file,
        "PanelComponent.rows",
        &hash,
        Some("readonly selected = signal<number | null>(null);\n"),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = TS_COMPONENT.replace(
        "  private rows: PanelRow[] = [];\n",
        "  private rows: PanelRow[] = [];\n  readonly selected = signal<number | null>(null);\n",
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_formats_typescript_through_the_configured_formatter() {
    let dir = TempDir::new("apply-typescript-format");
    dir.write(
        ".codec.toml",
        "[typescript]\nformat = \"sed 's/PLACEHOLDER/REPLACED/'\"\n",
    );
    let file = dir.write("panel.component.ts", TS_COMPONENT);
    let hash = symbol_hash(&file, "PanelComponent.track");
    let body = "track(_index: number, row: PanelRow): number {\n    const PLACEHOLDER = row.id;\n    return PLACEHOLDER;\n  }";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "PanelComponent.track",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let written = read(&file);
    assert!(!written.contains("PLACEHOLDER"), "{written}");
    assert!(written.contains("const REPLACED = row.id;"), "{written}");
    assert!(written.contains("return REPLACED;"), "{written}");
}

#[test]
fn apply_deletes_a_typescript_method_without_touching_its_neighbours() {
    let dir = TempDir::new("apply-typescript-delete");
    let file = dir.write("panel.component.ts", TS_COMPONENT);
    let hash = symbol_hash(&file, "PanelComponent.track");
    let yaml = transaction(&[op_yaml(
        "delete",
        &file,
        "PanelComponent.track",
        &hash,
        None,
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = TS_COMPONENT.replace(
        "\n  track(_index: number, row: PanelRow): number {\n    return row.id;\n  }\n",
        "\n",
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn apply_appends_a_jsx_method_to_a_tsx_class() {
    let dir = TempDir::new("apply-tsx-jsx");
    let source = "import { Component } from \"@angular/core\";\n\n@Component({ selector: \"app-widget\" })\nexport class WidgetComponent {\n  render(): unknown {\n    return <span className=\"a\">hello</span>;\n  }\n}\n";
    let file = dir.write("widget.component.tsx", source);
    let hash = symbol_hash(&file, "WidgetComponent");
    let body = "renderList(): unknown {\n  return (\n    <ul>\n      <li>one</li>\n      <li>two</li>\n    </ul>\n  );\n}";
    let yaml = transaction(&[op_yaml(
        "append_child",
        &file,
        "WidgetComponent",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--no-fmt"], &yaml);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let expected = source.replace(
        "    return <span className=\"a\">hello</span>;\n  }\n}\n",
        "    return <span className=\"a\">hello</span>;\n  }\n  renderList(): unknown {\n    return (\n      <ul>\n        <li>one</li>\n        <li>two</li>\n      </ul>\n    );\n  }\n}\n",
    );
    assert_eq!(read(&file), expected);
}

#[test]
fn check_parses_tsc_diagnostics() {
    let dir = TempDir::new("check-tsc");
    dir.write(
        ".codec.toml",
        "[typescript]\ncheck = \"printf '%s(2,5): error TS2322: Type string is not assignable\\n' {file}\"\n",
    );
    dir.write("panel.component.ts", TS_COMPONENT);
    let run = codec_in(&["check", "panel.component.ts"], &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout, "panel.component.ts:2-2 error TS2322 Type string is not assignable\n",
        "{}",
        run.stdout
    );
}

#[test]
fn apply_verify_rolls_back_on_a_tsc_style_error() {
    let dir = TempDir::new("verify-tsc");
    dir.write(
        ".codec.toml",
        "[typescript]\ncheck = \"grep -q BAD {file} && printf '%s(2,5): error TS2322: bad type\\n' {file} || true\"\n",
    );
    let file = dir.write("panel.component.ts", TS_COMPONENT);
    let original = read(&file);
    let hash = symbol_hash(&file, "PanelComponent.track");
    let body = "track(_index: number, row: PanelRow): number {\n    const BAD = row.id;\n    return BAD;\n  }";
    let yaml = transaction(&[op_yaml(
        "replace",
        &file,
        "PanelComponent.track",
        &hash,
        Some(body),
        None,
    )]);

    let run = codec_stdin(&["apply", "-", "--verify", "--no-fmt"], &yaml);

    assert_eq!(
        run.code, 7,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert_eq!(read(&file), original, "the file was not restored");
    assert!(
        run.stdout.contains(":2-2 error TS2322 bad type"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!verify-failed: 1 error(s); rolled back 1 file(s)"),
        "{}",
        run.stdout
    );
}

#[test]
fn apply_verify_rolls_back_on_a_real_tsc_error() {
    let available = Command::new("tsc")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    if !available {
        eprintln!("skipping: tsc is unavailable");
        return;
    }
    let dir = TempDir::new("verify-real-tsc");
    dir.write(
        "tsconfig.json",
        "{\"compilerOptions\":{\"strict\":true,\"noEmit\":true,\"target\":\"ES2022\",\"module\":\"ESNext\"},\"include\":[\"math.ts\"]}\n",
    );
    dir.write(".codec.toml", "[typescript]\ncheck = \"tsc --noEmit\"\n");
    let file = dir.write(
        "math.ts",
        "const value: number = 1;\n\nexport function target(): number {\n  return value;\n}\n",
    );
    let original = read(&file);
    let hash = symbol_hash(&file, "target");
    let body = "function target(): number {\n    return \"not a number\";\n  }";
    let yaml = transaction(&[op_yaml("replace", &file, "target", &hash, Some(body), None)]);

    let run = codec_stdin(&["apply", "-", "--verify", "--no-fmt"], &yaml);

    assert_eq!(
        run.code, 7,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert_eq!(read(&file), original, "the file was not restored");
    assert!(run.stdout.contains("error TS2322"), "{}", run.stdout);
    assert!(run.stdout.contains("math.ts:4-4"), "{}", run.stdout);
    assert!(
        run.stdout
            .contains("!verify-failed: 1 error(s); rolled back 1 file(s)"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_resolves_relative_paths_aliases_and_defaults() {
    let root = Path::new(ROOT).join("tests/fixtures/ts-refs");
    let target = root.join("src/lib/math.ts");

    let run = refs_run(&refs_target(&target, "add"), &root);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);

    let exact: Vec<&&str> = rows.iter().filter(|row| row.ends_with(" exact")).collect();
    assert_eq!(exact.len(), 5, "{}", run.stdout);
    for file in ["alias.ts", "alias-binding.ts", "baseurl.ts", "relative.ts"] {
        assert!(
            exact
                .iter()
                .any(|row| row.contains(&format!("features/{file}::"))),
            "missing exact row for {file}:\n{}",
            run.stdout
        );
    }
    assert!(
        exact
            .iter()
            .any(|row| row.contains("shadow.ts::importedTotal")),
        "the unshadowed import use must stay exact:\n{}",
        run.stdout
    );

    let guess: Vec<&&str> = rows.iter().filter(|row| row.ends_with(" guess")).collect();
    assert_eq!(guess.len(), 4, "{}", run.stdout);
    // A barrel re-export and `export *` name another module, not the target.
    for file in ["barrel.ts", "star-import.ts"] {
        assert!(
            guess
                .iter()
                .any(|row| row.contains(&format!("features/{file}::"))),
            "missing guess row for {file}:\n{}",
            run.stdout
        );
    }
    // A same-named local and a shadowing parameter are not the import.
    assert!(
        guess.iter().any(|row| row.contains("local.ts::localTotal")),
        "{}",
        run.stdout
    );
    assert!(
        guess.iter().any(|row| row.contains("shadow.ts::shadowed")),
        "{}",
        run.stdout
    );
    // A re-export clause is not a use site.
    assert!(!run.stdout.contains("lib/index.ts::"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!refs: 5 exact, 4 guess"),
        "{}",
        run.stdout
    );

    let default = refs_run(
        &refs_target(&root.join("src/lib/default.ts"), "greet"),
        &root,
    );
    assert_eq!(default.code, 0, "{}", default.stderr);
    let default_rows = refs_rows(&default.stdout);
    assert_eq!(default_rows.len(), 1, "{}", default.stdout);
    assert!(
        default_rows[0].contains("default-import.ts::message:3 "),
        "{}",
        default.stdout
    );
    assert!(default_rows[0].ends_with(" exact"), "{}", default.stdout);
}

#[test]
fn refs_typescript_without_a_tsconfig_keeps_every_row_guess() {
    let dir = TempDir::new("refs-ts-no-config");
    let target = dir.write(
        "math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "use.ts",
        "import { add } from \"./math\";\nexport const total = add(1, 2);\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with(" guess"), "{}", run.stdout);
    assert!(
        run.stdout.contains("!refs: 0 exact, 1 guess"),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_with_an_unparsable_tsconfig_keeps_every_row_guess() {
    let dir = TempDir::new("refs-ts-broken-config");
    dir.write("tsconfig.json", "{ this is not json");
    let target = dir.write(
        "math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "use.ts",
        "import { add } from \"./math\";\nexport const total = add(1, 2);\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.is_empty(), "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].ends_with(" guess"), "{}", run.stdout);
}

#[test]
fn refs_typescript_resolves_each_importer_with_its_own_tsconfig() {
    let dir = TempDir::new("refs-ts-two-configs");
    let config = r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#;
    dir.write("a/tsconfig.json", config);
    dir.write("b/tsconfig.json", config);
    let target = dir.write(
        "a/src/lib.ts",
        "export function helper(): number { return 1; }\n",
    );
    dir.write(
        "a/src/ok.ts",
        "import { helper } from \"@/lib\";\nexport const ok = helper();\n",
    );
    dir.write(
        "b/src/lib.ts",
        "export function helper(): number { return 2; }\n",
    );
    dir.write(
        "b/src/use.ts",
        "import { helper } from \"@/lib\";\nexport const use = helper();\n",
    );

    let run = refs_run(&refs_target(&target, "helper"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    let exact: Vec<&&str> = rows.iter().filter(|row| row.ends_with(" exact")).collect();
    assert_eq!(exact.len(), 1, "{}", run.stdout);
    assert!(exact[0].contains("a/src/ok.ts"), "{}", run.stdout);
    let guess = rows
        .iter()
        .find(|row| row.contains("b/src/use.ts"))
        .expect("the other project's import must be a row");
    assert!(
        guess.ends_with(" guess"),
        "a config from another directory must not promote this row:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_uses_only_the_best_paths_pattern() {
    let dir = TempDir::new("refs-ts-path-precedence");
    dir.write(
        "tsconfig.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["fallback/*"],"@/lib/*":["special/*"]}}}"#,
    );
    let target = dir.write(
        "fallback/lib/math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "src/use.ts",
        "import { add } from \"@/lib/math\";\nexport const total = add(1, 2);\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(
        rows[0].ends_with(" guess"),
        "the best pattern's missing target must not fall back:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_child_paths_replace_inherited_paths() {
    let dir = TempDir::new("refs-ts-extends-paths");
    dir.write(
        "tsconfig.base.json",
        r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["child/src/*"]}}}"#,
    );
    dir.write(
        "child/tsconfig.json",
        r##"{"extends":"../tsconfig.base.json","compilerOptions":{"baseUrl":".","paths":{"#/*":["src/*"]}}}"##,
    );
    let target = dir.write(
        "child/src/math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "child/src/use.ts",
        "import { add as at } from \"@/math\";\nimport { add as hash } from \"#/math\";\nexport const a = at(1, 2);\nexport const b = hash(1, 2);\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    let inherited = rows
        .iter()
        .find(|row| row.contains("use.ts::a:"))
        .expect("the inherited-alias row");
    assert!(
        inherited.ends_with(" guess"),
        "a child paths object must replace, not merge, the parent:\n{}",
        run.stdout
    );
    let own = rows
        .iter()
        .find(|row| row.contains("use.ts::b:"))
        .expect("the child-alias row");
    assert!(own.ends_with(" exact"), "{}", run.stdout);
}

#[test]
fn refs_typescript_finds_an_aliased_default_import() {
    let dir = TempDir::new("refs-ts-default-alias");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write(
        "default.ts",
        "export default function greet(name: string): string { return name; }\n",
    );
    dir.write(
        "use.ts",
        "import g from \"./default\";\nexport const message = g(\"codec\");\n",
    );

    let run = refs_run(&refs_target(&target, "greet"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("use.ts::message:2 "), "{}", run.stdout);
    assert!(
        rows[0].ends_with(" exact"),
        "the prefilter must not drop a default import with a different local name:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_finds_a_renamed_export() {
    let dir = TempDir::new("refs-ts-renamed-export");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write(
        "math.ts",
        "function add(a: number, b: number): number { return a + b; }\nexport { add as sum };\n",
    );
    dir.write(
        "use.ts",
        "import { sum } from \"./math\";\nexport const total = sum(1, 2);\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 1, "{}", run.stdout);
    assert!(rows[0].contains("use.ts::total:2 "), "{}", run.stdout);
    assert!(
        rows[0].ends_with(" exact"),
        "the prefilter must follow an export alias:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_shadowing_parameters_and_later_bindings_are_guess() {
    let dir = TempDir::new("refs-ts-shadow-scope");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write(
        "math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "arrow.ts",
        "import { add } from \"./math\";\nexport const inc = add => add + 1;\n",
    );
    dir.write(
        "later.ts",
        "import { add } from \"./math\";\nexport function run() {\n  const first = add(1, 2);\n  let add = 3;\n  return first + add;\n}\n",
    );
    dir.write(
        "hoisted-var.ts",
        "import { add } from \"./math\";\nexport function run() {\n  const first = add(1, 2);\n  var add = 3;\n  return first + add;\n}\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(refs_count(&rows, " exact"), 0, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" guess")),
        "{}",
        run.stdout
    );
    // The arrow parameter is excluded as a binding, leaving only the body use.
    assert_eq!(
        rows.iter().filter(|row| row.contains("arrow.ts")).count(),
        1,
        "{}",
        run.stdout
    );
    assert!(
        rows.iter().any(|row| row.contains("arrow.ts::inc")),
        "{}",
        run.stdout
    );
    for file in ["later.ts", "hoisted-var.ts"] {
        assert_eq!(
            rows.iter().filter(|row| row.contains(file)).count(),
            2,
            "{}",
            run.stdout
        );
    }
}

#[test]
fn refs_tsx_ignores_intrinsic_jsx_tags() {
    let dir = TempDir::new("refs-tsx-intrinsic");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write(
        "lib.tsx",
        "export function div(): string { return \"div\"; }\n",
    );
    dir.write(
        "use.tsx",
        "import { div } from \"./lib\";\nexport const view = () => <div />;\n",
    );

    let run = refs_run(&refs_target(&target, "div"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        refs_rows(&run.stdout).is_empty(),
        "a lowercase JSX tag is an intrinsic element, not a binding use:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_qualified_type_names_are_guess() {
    let dir = TempDir::new("refs-ts-qualified-type");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write("lib/bar.ts", "export interface Bar { x: number; }\n");
    dir.write("foo.ts", "export interface Bar { y: string; }\n");
    dir.write(
        "use.ts",
        "import { Bar } from \"./lib/bar\";\nimport * as Foo from \"./foo\";\nexport type T = Foo.Bar;\nexport const keep: Bar = { x: 1 };\n",
    );

    let run = refs_run(&refs_target(&target, "Bar"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    let qualified = rows
        .iter()
        .find(|row| row.contains("use.ts::T:"))
        .expect("the qualified type row");
    assert!(
        qualified.ends_with(" guess"),
        "Foo.Bar is not the imported Bar:\n{}",
        run.stdout
    );
    let plain = rows
        .iter()
        .find(|row| row.contains("use.ts::keep:"))
        .expect("the direct type row");
    assert!(plain.ends_with(" exact"), "{}", run.stdout);
}

#[test]
fn refs_typescript_var_in_a_for_head_shadows_the_function() {
    let dir = TempDir::new("refs-ts-for-head-var");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write(
        "lib/math.ts",
        "export function add(a: number, b: number): number { return a + b; }\n",
    );
    dir.write(
        "use.ts",
        "import { add } from \"./lib/math\";\nexport function of(xs: any[]) {\n  for (var add of xs) {}\n  return add(1, 2);\n}\nexport function inn(obj: any) {\n  for (var add in obj) {}\n  return add(1, 2);\n}\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 2, "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" guess")),
        "a for-head var shadows for the whole function:\n{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_infer_mapped_and_index_names_are_bindings() {
    let dir = TempDir::new("refs-ts-type-bindings");
    dir.write("tsconfig.json", "{}\n");
    let target = dir.write("lib/math.ts", "export interface add { value: number; }\n");
    dir.write(
        "use.ts",
        "import { add } from \"./lib/math\";\ntype T<X> = X extends infer add ? add : never;\ntype M<T> = { [add in keyof T]: add };\ninterface I { [add: string]: number; }\nexport const keep: add = { value: 1 };\n",
    );

    let run = refs_run(&refs_target(&target, "add"), &dir.path);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert_eq!(rows.len(), 3, "{}", run.stdout);
    assert_eq!(refs_count(&rows, " exact"), 1, "{}", run.stdout);
    assert!(
        rows.iter()
            .any(|row| row.contains("use.ts::T:") && row.ends_with(" guess")),
        "{}",
        run.stdout
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("use.ts::M:") && row.ends_with(" guess")),
        "{}",
        run.stdout
    );
    assert!(
        rows.iter()
            .any(|row| row.contains("use.ts::keep:") && row.ends_with(" exact")),
        "{}",
        run.stdout
    );
}

#[test]
fn refs_typescript_returns_labelled_guess_rows() {
    let run = codec(&["refs", "fixtures/Point.ts::Point.x", "--root", "fixtures"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert!(!rows.is_empty(), "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" guess")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!labels (typescript): exact only when a static import resolves"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!syntax-only: exact means one static import that resolves"),
        "{}",
        run.stdout
    );
    assert!(
        !run.stdout
            .contains("!syntax-only: exact means one same-file, unqualified declaration"),
        "TypeScript must not print the same-file warning:\n{}",
        run.stdout
    );
    assert!(run.stdout.contains("!refs: 0 exact,"), "{}", run.stdout);
}

#[test]
fn refs_go_returns_labelled_guess_rows() {
    let run = codec(&["refs", "fixtures/point.go::Point", "--root", "fixtures"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let rows = refs_rows(&run.stdout);
    assert!(!rows.is_empty(), "{}", run.stdout);
    assert!(
        rows.iter().all(|row| row.ends_with(" guess")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("!labels (go): every reference is guess"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("!refs: 0 exact,"), "{}", run.stdout);
}

#[test]
fn init_detects_go_and_typescript() {
    let dir = TempDir::new("init-new-langs");
    dir.write("main.go", "package main\n");
    dir.write("app.ts", "export const x = 1;\n");
    let root = dir.path.to_str().expect("utf-8 path");

    let run = codec(&["init", root]);

    assert_eq!(run.code, 0, "{}", run.stderr);
    let config = read(&dir.path.join(".codec.toml"));
    assert!(config.contains("[go]"), "{config}");
    assert!(config.contains("[typescript]"), "{config}");
    assert!(config.contains("go vet"), "{config}");
    assert!(config.contains("npx tsc"), "{config}");
}

#[test]
fn check_parse_only_accepts_all_new_languages() {
    let run = codec(&[
        "check",
        "--parse-only",
        "fixtures/Point.ts",
        "fixtures/App.tsx",
        "fixtures/tool.js",
        "fixtures/point.go",
    ]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
}

#[test]
fn show_rev_matches_a_worktree_at_that_revision() {
    let fixture = revision_fixture("rev-show");
    let dir = &fixture.dir.path;

    let rev = codec_in(
        &["show", "--rev", &fixture.second, "src/lib.rs::new_name"],
        dir,
    );
    assert_eq!(rev.code, 0, "{}", rev.stderr);
    assert!(rev.stdout.contains("pub fn new_name"), "{}", rev.stdout);

    let worktree = dir.join("at-second");
    let worktree_text = worktree.to_str().expect("utf-8 path");
    git(
        dir,
        &[
            "worktree",
            "add",
            "--detach",
            worktree_text,
            &fixture.second,
        ],
    );
    let checked_out = codec_in(&["show", "src/lib.rs::new_name"], &worktree);
    git(dir, &["worktree", "remove", "--force", worktree_text]);
    assert_eq!(rev.stdout, checked_out.stdout);

    let missing = codec_in(&["show", "src/lib.rs::new_name"], dir);
    assert_eq!(missing.code, 1, "{}", missing.stderr);
    assert!(
        missing.stderr.contains("symbol not found"),
        "{}",
        missing.stderr
    );
    let old = codec_in(&["show", "src/lib.rs::old_name"], dir);
    assert_eq!(old.code, 0, "{}", old.stderr);
}

#[test]
fn rev_read_commands_see_the_second_commit() {
    let fixture = revision_fixture("rev-read");
    let dir = &fixture.dir.path;
    let second = &fixture.second;

    let outline = codec_in(&["outline", "--rev", second, "src/lib.rs"], dir);
    assert_eq!(outline.code, 0, "{}", outline.stderr);
    assert!(outline.stdout.contains("new_name"), "{}", outline.stdout);
    let working = codec_in(&["outline", "src/lib.rs"], dir);
    assert_eq!(working.code, 0, "{}", working.stderr);
    assert!(!working.stdout.contains("new_name"), "{}", working.stdout);

    let find = codec_in(
        &[
            "find",
            "--rev",
            second,
            "old_name($$$A)",
            "--in",
            "src/lib.rs",
        ],
        dir,
    );
    assert_eq!(find.code, 0, "{}", find.stderr);
    assert!(
        find.stdout.contains("src/lib.rs::new_name"),
        "{}",
        find.stdout
    );
    let working = codec_in(&["find", "old_name($$$A)", "--in", "src/lib.rs"], dir);
    assert_eq!(working.code, 0, "{}", working.stderr);
    assert!(!working.stdout.contains("new_name"), "{}", working.stdout);

    let tree = codec_in(&["tree", "--rev", second, "src"], dir);
    assert_eq!(tree.code, 0, "{}", tree.stderr);
    assert!(tree.stdout.contains("lib.rs (2 decls)"), "{}", tree.stdout);
    let working = codec_in(&["tree", "src"], dir);
    assert_eq!(working.code, 0, "{}", working.stderr);
    assert!(
        working.stdout.contains("lib.rs (1 decl)"),
        "{}",
        working.stdout
    );

    let refs = codec_in(
        &[
            "refs",
            "--rev",
            second,
            "src/lib.rs::new_name",
            "--root",
            "src",
        ],
        dir,
    );
    assert_eq!(refs.code, 0, "{}", refs.stderr);
    assert!(refs.stdout.contains("src/main.rs::main"), "{}", refs.stdout);
    let working = codec_in(&["refs", "src/lib.rs::new_name", "--root", "src"], dir);
    assert_eq!(working.code, 1, "{}", working.stderr);
    assert!(
        working.stderr.contains("symbol not found"),
        "{}",
        working.stderr
    );

    let first = codec_in(&["outline", "--rev", &fixture.first, "src/lib.rs"], dir);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(!first.stdout.contains("new_name"), "{}", first.stdout);
}

#[test]
fn rev_refs_resolves_typescript_imports_at_the_revision() {
    let dir = TempDir::new("rev-typescript");
    git(&dir.path, &["init", "--quiet"]);
    dir.write(
        "tsconfig.json",
        "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@lib/*\":[\"src/lib/*\"]}}}\n",
    );
    dir.write(
        "src/lib/math.ts",
        "export function add(a: number, b: number) { return a + b; }\n",
    );
    dir.write(
        "src/main.ts",
        "import { add } from \"./lib/math\";\nexport const x = add(1, 2);\n",
    );
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "first"]);
    let first = git(&dir.path, &["rev-parse", "HEAD"]);

    dir.write(
        "src/lib/math.ts",
        "export function add(a: number, b: number) { return a + b; }\nexport function sub(a: number, b: number) { return a - b; }\n",
    );
    dir.write(
        "src/main.ts",
        "import { add, sub } from \"./lib/math\";\nexport const x = add(1, 2);\nexport const y = sub(3, 4);\n",
    );
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "second"]);
    let second = git(&dir.path, &["rev-parse", "HEAD"]);
    git(&dir.path, &["reset", "--hard", "--quiet", &first]);

    let run = codec_in(
        &[
            "refs",
            "--rev",
            &second,
            "src/lib/math.ts::sub",
            "--root",
            "src",
        ],
        &dir.path,
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("src/main.ts::y"), "{}", run.stdout);
    assert!(run.stdout.contains(" exact"), "{}", run.stdout);
}

#[test]
fn rev_paths_resolve_from_the_current_directory_and_the_repo_root() {
    let fixture = revision_fixture("rev-paths");
    let src = fixture.dir.path.join("src");

    let local = codec_in(
        &["show", "--rev", &fixture.second, "lib.rs::new_name"],
        &src,
    );
    assert_eq!(local.code, 0, "{}", local.stderr);
    assert!(
        local.stdout.starts_with("lib.rs::new_name"),
        "{}",
        local.stdout
    );

    let rooted = codec_in(
        &["show", "--rev", &fixture.second, "src/lib.rs::new_name"],
        &src,
    );
    assert_eq!(rooted.code, 0, "{}", rooted.stderr);
    assert!(
        rooted.stdout.starts_with("src/lib.rs::new_name"),
        "{}",
        rooted.stdout
    );
    assert_eq!(
        local.stdout.split_whitespace().last(),
        rooted.stdout.split_whitespace().last()
    );
}

#[test]
fn rev_apply_and_rev_errors_use_the_documented_exit_codes() {
    let fixture = revision_fixture("rev-errors");
    let dir = &fixture.dir.path;

    let apply = codec_in(&["apply", "--rev", &fixture.second, "-"], dir);
    assert_eq!(apply.code, 2, "{}", apply.stderr);
    assert!(apply.stderr.contains("--rev"), "{}", apply.stderr);

    let missing_rev = codec_in(&["outline", "--rev", "no-such-revision", "src/lib.rs"], dir);
    assert_eq!(missing_rev.code, 2, "{}", missing_rev.stderr);
    assert!(
        missing_rev.stderr.contains("no-such-revision"),
        "{}",
        missing_rev.stderr
    );

    let missing_path = codec_in(
        &["outline", "--rev", &fixture.second, "src/missing.rs"],
        dir,
    );
    assert_eq!(missing_path.code, 1, "{}", missing_path.stderr);
    assert!(
        missing_path.stderr.contains("no such path"),
        "{}",
        missing_path.stderr
    );
    assert!(
        missing_path.stderr.contains(&fixture.second),
        "{}",
        missing_path.stderr
    );

    for args in [
        vec!["tree", "--rev", &fixture.second, "src/missing"],
        vec![
            "find",
            "--rev",
            &fixture.second,
            "old_name($$$A)",
            "--in",
            "src/missing",
        ],
        vec![
            "refs",
            "--rev",
            &fixture.second,
            "src/lib.rs::new_name",
            "--root",
            "src/missing",
        ],
    ] {
        let run = codec_in(&args, dir);
        assert_eq!(run.code, 1, "{args:?}: {}", run.stderr);
        assert!(
            run.stderr.contains(&fixture.second),
            "{args:?}: {}",
            run.stderr
        );
    }
}

#[cfg(unix)]
#[test]
fn rev_skips_a_tracked_symlink_and_rejects_it_as_a_target() {
    let dir = TempDir::new("rev-symlink");
    git(&dir.path, &["init", "--quiet"]);
    dir.write("src/lib.rs", "pub fn target() -> u32 {\n    1\n}\n");
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "first"]);
    let first = git(&dir.path, &["rev-parse", "HEAD"]);

    dir.write(
        "src/lib.rs",
        "pub fn target() -> u32 {\n    2\n}\n\npub fn second() -> u32 {\n    3\n}\n",
    );
    std::os::unix::fs::symlink("lib.rs", dir.path.join("src/link.rs")).expect("create symlink");
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "second"]);
    let second = git(&dir.path, &["rev-parse", "HEAD"]);
    git(&dir.path, &["reset", "--hard", "--quiet", &first]);

    let tree = codec_in(&["tree", "--rev", &second, "src"], &dir.path);
    assert_eq!(tree.code, 0, "{}", tree.stderr);
    assert!(tree.stdout.contains("lib.rs (2 decls)"), "{}", tree.stdout);
    assert!(!tree.stdout.contains("link.rs"), "{}", tree.stdout);

    let find = codec_in(
        &[
            "find",
            "--rev",
            &second,
            "pub fn target($$$A) -> u32 { $$$B }",
            "--in",
            "src",
        ],
        &dir.path,
    );
    assert_eq!(find.code, 0, "{}", find.stderr);
    assert!(
        find.stdout.contains("src/lib.rs::target"),
        "{}",
        find.stdout
    );
    assert!(!find.stdout.contains("link.rs"), "{}", find.stdout);

    for args in [
        vec!["show", "--rev", &second, "src/link.rs::target"],
        vec!["outline", "--rev", &second, "src/link.rs"],
    ] {
        let run = codec_in(&args, &dir.path);
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert!(run.stderr.contains("symlink"), "{args:?}: {}", run.stderr);
        assert!(
            run.stderr.contains("src/link.rs"),
            "{args:?}: {}",
            run.stderr
        );
    }

    let target = codec_in(&["show", "--rev", &second, "src/lib.rs::second"], &dir.path);
    assert_eq!(target.code, 0, "{}", target.stderr);
    assert!(target.stdout.contains("pub fn second"), "{}", target.stdout);
}

#[test]
fn rev_reads_a_bare_repository() {
    let source = TempDir::new("rev-bare-source");
    git(&source.path, &["init", "--quiet"]);
    source.write("src/lib.rs", "pub fn plain() {}\n");
    git(&source.path, &["add", "."]);
    git(&source.path, &["commit", "--quiet", "-m", "first"]);

    let bare = TempDir::new("rev-bare");
    let bare_path = bare.path.join("repo.git");
    git(
        &source.path,
        &[
            "clone",
            "--bare",
            source.path.to_str().expect("utf-8 path"),
            bare_path.to_str().expect("utf-8 path"),
        ],
    );

    let run = codec_in(&["show", "--rev", "HEAD", "src/lib.rs::plain"], &bare_path);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("pub fn plain"), "{}", run.stdout);
}

#[test]
fn rev_mode_treats_a_colon_path_literally() {
    let dir = TempDir::new("rev-magic-path");
    git(&dir.path, &["init", "--quiet"]);
    dir.write(":magic/plain.rs", "pub fn plain() {}\n");
    git(&dir.path, &["add", "."]);
    git(&dir.path, &["commit", "--quiet", "-m", "first"]);

    let run = codec_in(&["outline", "--rev", "HEAD", ":magic/plain.rs"], &dir.path);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("plain"), "{}", run.stdout);
}

#[test]
fn read_commands_still_work_without_a_git_repository() {
    let dir = TempDir::new("no-git-read");
    dir.write("src/lib.rs", "pub fn plain() {}\n");

    let outline = codec_in(&["outline", "src/lib.rs"], &dir.path);
    assert_eq!(outline.code, 0, "{}", outline.stderr);
    assert!(outline.stdout.contains("plain"), "{}", outline.stdout);

    let rev = codec_in(&["outline", "--rev", "HEAD", "src/lib.rs"], &dir.path);
    assert_eq!(rev.code, 2, "{}", rev.stderr);
}

#[test]
fn rev_mode_does_not_touch_the_working_tree_or_index() {
    let fixture = revision_fixture("rev-readonly");
    let dir = &fixture.dir.path;
    let second = &fixture.second;
    assert_eq!(git(dir, &["status", "--porcelain"]), "");

    let index = dir.join(".git/index");
    let before_index = std::fs::read(&index).expect("read index");
    let before_lib = std::fs::read(dir.join("src/lib.rs")).expect("read lib");
    let before_main = std::fs::read(dir.join("src/main.rs")).expect("read main");

    let commands: &[&[&str]] = &[
        &["outline", "--rev", second, "src/lib.rs"],
        &["show", "--rev", second, "src/lib.rs::new_name"],
        &["find", "--rev", second, "old_name($$$A)", "--in", "src"],
        &["tree", "--rev", second, "src"],
        &[
            "refs",
            "--rev",
            second,
            "src/lib.rs::new_name",
            "--root",
            "src",
        ],
    ];
    for args in commands {
        let run = codec_in(args, dir);
        assert_eq!(run.code, 0, "{:?}: {}", args, run.stderr);
    }

    assert_eq!(std::fs::read(&index).expect("read index"), before_index);
    assert_eq!(
        std::fs::read(dir.join("src/lib.rs")).expect("read lib"),
        before_lib
    );
    assert_eq!(
        std::fs::read(dir.join("src/main.rs")).expect("read main"),
        before_main
    );
    assert_eq!(git(dir, &["status", "--porcelain"]), "");
}
