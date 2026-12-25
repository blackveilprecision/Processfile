//! The word budget of the architecture.

use std::process::Command;

#[test]
fn word_budget_warns_and_then_fails() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("text.md");
    let check = || {
        let mut command = Command::new("sh");
        let output = command.arg("scripts/word-budget.sh").arg(&file).output();
        let output = output.unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    };
    for (words, passes, says) in [
        (3200, true, "Architecture: 3200 words"),
        (3201, true, "WARNING: architecture: 3201 words"),
        (3500, true, "WARNING: architecture: 3500 words"),
        (3501, false, "ERROR: architecture: 3501 words"),
    ] {
        // Every kind of whitespace separates, and marks of tables, headings and code count like any other word.
        let text = "# a\n\n| §1 |\t`b` |\n```\nc\n```\n";
        let text = text.to_string() + &"word\n".repeat(words - 10);
        std::fs::write(&file, text).unwrap();
        let (passed, said) = check();
        assert_eq!(passed, passes, "{said}");
        assert!(said.starts_with(says), "{said}");
    }
    // Without any text, something is wrong.
    for text in ["", " \n\t\n"] {
        std::fs::write(&file, text).unwrap();
        let (passed, said) = check();
        assert!(!passed && said.contains("is empty"), "{said}");
    }
    std::fs::remove_file(&file).unwrap();
    let (passed, said) = check();
    assert!(!passed && said.contains("text.md"), "{said}");
}
