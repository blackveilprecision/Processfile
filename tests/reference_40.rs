use processfile::boundary::{Boundary, Stage, Variables};
use processfile::settings::{AllowedReason, Permission, SETTINGS, Settings};
use std::fs;

const EXAMPLE: &str = include_str!("../examples/reference/settings.yaml");

fn read(text: &str) -> Result<Settings, String> {
    let state = tempfile::tempdir().unwrap();
    fs::write(state.path().join(SETTINGS), text).unwrap();
    Settings::read(state.path())
}

#[test]
fn example_reads_as_annotated() {
    let settings = read(EXAMPLE).unwrap();
    assert_eq!(settings.writable, ["~/.local/share/example-build-tool"]);
    assert_eq!(settings.delegates.len(), 1);
    let grant = &settings.delegates[0];
    assert_eq!(grant.delegate, "example-reviewer");
    assert_eq!(grant.granted_by, "Example Owner");
    assert_eq!(grant.repository, "/example/project");
    assert_eq!(grant.target, "main");
    assert_eq!(grant.may, [Permission::Approve, Permission::Fix].into());
    assert_eq!(
        grant.allow_reasons,
        [
            AllowedReason::BrokenCompatibility,
            AllowedReason::LastingConsequences
        ]
        .into()
    );

    let variant = |from: &str, to: &str| {
        assert!(EXAMPLE.contains(from), "{from}");
        read(&EXAMPLE.replace(from, to))
    };
    let entry = settings.authorization("1a2b3c4d").unwrap();
    assert_eq!(entry.delegate, grant.delegate);
    assert_eq!(entry.granted_by, grant.granted_by);
    assert_eq!(entry.repository, grant.repository);
    assert_eq!(entry.target, grant.target);
    assert!(variant("1a2b3c4d", "*").is_err());
    assert!(variant(&entry.tree, "abc").is_err());
    assert!(variant(&entry.base, &entry.base.to_uppercase()).is_err());
    let block = include_str!("../README.md")
        .split_once("```yaml\nauthorizations:")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let example = read(&format!("authorizations:{block}")).unwrap();
    assert_eq!(example.authorization(&entry.run).unwrap().tree, entry.tree);
    let may = "may: [approve, fix]";
    let reasons = "allow_reasons: [broken_compatibility, lasting_consequences]";
    assert_eq!(
        variant(may, "").unwrap().delegates[0].may,
        [Permission::Approve].into()
    );
    assert_eq!(
        variant(may, "may: [fix]").unwrap().delegates[0].may,
        [Permission::Fix].into()
    );
    assert!(
        variant(reasons, "").unwrap().delegates[0]
            .allow_reasons
            .is_empty()
    );
    assert!(variant(may, "may: []").is_err());
    assert!(variant(reasons, "allow_reasons: []").is_err());
    assert!(variant("Example Owner", "example-reviewer").is_err());

    let state = tempfile::tempdir().unwrap();
    for defaults in [Settings::read(state.path()).unwrap(), read("").unwrap()] {
        assert!(defaults.writable.is_empty());
        assert!(defaults.delegates.is_empty());
        assert!(defaults.authorizations.is_empty());
    }
}

#[test]
fn example_grant_matches_only_its_repository_and_branch() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let git = project.join(".git");
    let other = root.path().join("other/.git");
    let subdir = project.join("src");
    for path in [&git, &other, &subdir] {
        fs::create_dir_all(path).unwrap();
    }
    let git = git.to_str().unwrap();
    let mut settings = read(EXAMPLE).unwrap();
    assert!(settings.grants(git, "main").unwrap().is_empty());

    settings.delegates[0].repository = project.to_str().unwrap().into();
    assert_eq!(settings.grants(git, "main").unwrap(), settings.delegates);
    for target in ["other", "Main"] {
        assert!(settings.grants(git, target).unwrap().is_empty());
    }
    assert!(
        settings
            .grants(other.to_str().unwrap(), "main")
            .unwrap()
            .is_empty()
    );

    settings.delegates[0].repository = subdir.to_str().unwrap().into();
    assert!(settings.grants(git, "main").unwrap().is_empty());
    settings.delegates[0].repository = git.into();
    assert_eq!(settings.grants(git, "main").unwrap(), settings.delegates);

    let mut duplicate = settings.delegates[0].clone();
    duplicate.delegate.make_ascii_uppercase();
    settings.delegates.push(duplicate);
    assert!(
        settings
            .grants(git, "main")
            .unwrap_err()
            .contains("several grants")
    );
}

#[test]
fn example_writable_place_is_needed_and_must_exist() {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = directory.path().canonicalize().unwrap();
    let project = home.join("project");
    let state = home.join("state");
    let check = state.join("runs/one/check");
    fs::create_dir(&project).unwrap();
    fs::create_dir_all(&check).unwrap();
    fs::write(state.join(SETTINGS), EXAMPLE).unwrap();

    let variables = Variables::from([("HOME".into(), home.to_str().unwrap().into())]);
    let stage = Stage {
        state: &state,
        checkouts: vec![project],
        workspace: &check,
        writable: vec![check.clone()],
        readable: Vec::new(),
        agent: None,
        account: None,
    };
    let error = Boundary::new(&stage, &variables).unwrap_err();
    assert!(
        error.contains(SETTINGS) && error.contains("does not exist"),
        "{error}"
    );

    let tool = home.join(".local/share/example-build-tool");
    fs::create_dir_all(&tool).unwrap();
    let includes_tool = || {
        let boundary = Boundary::new(&stage, &variables).unwrap();
        boundary
            .prefix
            .iter()
            .any(|arg| arg.contains(tool.to_str().unwrap()))
    };
    assert!(includes_tool());
    fs::remove_file(state.join(SETTINGS)).unwrap();
    assert!(!includes_tool());
}
