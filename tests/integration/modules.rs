//! The list of modules that agents look at before they open files, and what it has to say of each.

use std::fs;
use std::path::Path;
use std::process::Output;

use crate::common::with_git;

/// `scripts/modules.sh` in `repository`. On macOS, `/bin/bash` is the old one that the script has
/// to work with.
fn list(repository: &Path, layer: &[&str]) -> Output {
    with_git("/bin/bash")
        .arg(repository.join("scripts/modules.sh"))
        .args(layer)
        .output()
        .expect("run the script")
}

fn lines(repository: &Path, layer: &[&str]) -> Vec<String> {
    let output = list(repository, layer);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    text.lines().map(str::to_string).collect()
}

/// A repository with the script and these files.
fn repository(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("tempdir");
    let script = root.path().join("scripts/modules.sh");
    fs::create_dir_all(script.parent().unwrap()).expect("scripts");
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/modules.sh");
    fs::copy(original, script).expect("copy the script");
    for (path, text) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).expect("directory");
        fs::write(path, text).expect("module");
    }
    root
}

#[test]
fn every_module_says_what_it_is_for() {
    let listed = lines(Path::new(env!("CARGO_MANIFEST_DIR")), &[]);
    assert!(listed.len() > 300, "only {} modules", listed.len());

    let silent: Vec<_> = listed.iter().filter(|line| !line.ends_with('.')).collect();
    assert!(
        silent.is_empty(),
        "these files need a `//!` comment at their beginning, whose first sentence says what the \
         module is for and ends with a full stop: {silent:#?}"
    );
}

#[test]
fn a_module_is_listed_with_its_whole_first_sentence() {
    let root = repository(&[
        ("src/main.rs", "//! The program.\n\nmod service;\n"),
        (
            "src/service/mod.rs",
            "//! What `x.rs` does for\n//! version 1.5, e.g. this.  \n//! Not this.\n\nmod queue;\n",
        ),
        (
            "src/service/heading.rs",
            "//! A heading without a full stop\n//!\n//! A paragraph.\n",
        ),
        (
            "src/service/quote.rs",
            "//! It says (\"so.\") `b` is next.\n",
        ),
        (
            "src/service/late.rs",
            "// A remark.\n#![allow(dead_code)]\n//! After an attribute.\n",
        ),
        (
            "src/service/silent.rs",
            "/// Of the function.\nfn f() {}\nconst TEXT: &str = \"\n//! In a text.\n\";\n",
        ),
        ("src/store/mod.rs", "//! The database! And more.\n"),
    ]);

    let service = [
        "src/service/heading.rs: A heading without a full stop",
        "src/service/late.rs: After an attribute.",
        "src/service/mod.rs: What `x.rs` does for version 1.5, e.g. this.",
        "src/service/quote.rs: It says (\"so.\")",
        "src/service/silent.rs: (no `//!` comment)",
    ];
    assert_eq!(lines(root.path(), &["service"]), service);
    let all = [
        &["src/main.rs: The program."],
        &service[..],
        &["src/store/mod.rs: The database!"],
    ];
    assert_eq!(lines(root.path(), &[]), all.concat());
}

/// The name of a module does not say whether it is one.
#[test]
fn test_modules_are_left_out() {
    let root = repository(&[
        (
            "src/main.rs",
            "//! The program.\n\nmod store;\n#[cfg(test)]\nmod test_hub;\nmod tests;\n",
        ),
        ("src/test_hub.rs", "//! A stand-in.\n"),
        ("src/tests.rs", "//! No test module, whatever its name.\n"),
        (
            "src/store/mod.rs",
            "//! The store.\n\nmod agent_tests;\nmod queue;\n\
             #[cfg(test)]\n#[allow(dead_code)]\n// For both.\npub(super) mod test_support;\n",
        ),
        (
            "src/store/agent_tests.rs",
            "//! The tests that agents run.\n\n#[cfg(test)]\nmod tests {\n    fn f() {}\n}\n\nmod a;\n",
        ),
        ("src/store/agent_tests/a.rs", "//! A part of it.\n"),
        ("src/store/test_support/mod.rs", "//! Fixtures.\n"),
        ("src/store/test_support/boards.rs", "//! Boards.\n"),
        (
            "src/store/queue.rs",
            "//! A queue.\n\n#[cfg(test)]\nmod tests;\n",
        ),
        ("src/store/queue/tests.rs", "//! Its tests.\n"),
    ]);

    assert_eq!(
        lines(root.path(), &[]),
        [
            "src/main.rs: The program.",
            "src/store/agent_tests.rs: The tests that agents run.",
            "src/store/agent_tests/a.rs: A part of it.",
            "src/store/mod.rs: The store.",
            "src/store/queue.rs: A queue.",
            "src/tests.rs: No test module, whatever its name.",
        ]
    );
}

#[test]
fn a_wrong_layer_is_refused_with_the_names_that_there_are() {
    let root = repository(&[
        ("src/main.rs", "//! The program.\n"),
        ("src/service/mod.rs", "//! The services.\n"),
        ("src/store/mod.rs", "//! The store.\n"),
    ]);

    for wrong in [
        &["servce"][..],
        &["main.rs"],
        &[".."],
        &[""],
        &["service store"],
        &["service", "store"],
    ] {
        let output = list(root.path(), wrong);
        assert_eq!(output.status.code(), Some(2), "{wrong:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{wrong:?}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains(&wrong.join(" ")), "{wrong:?}: {error}");
        assert!(error.contains("layers: service store\n"), "{error}");
    }
}
