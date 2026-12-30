use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_moxsmith"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn offline_example_is_read_only() {
    let output = run(&["--demo", "--dry-run"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("DEMO · DRY-RUN") && text.contains("ct/502 · excluded"));
    assert!(text.contains("compose/501/webstack/frontend"));
    assert!(
        text.contains(
            "compose/503/sample-app/worker · skipped · Container health check: unhealthy"
        )
    );
    assert!(text.lines().last().unwrap().contains("node/node-alpha ·"));
}

#[test]
fn no_unattended_or_piped_confirmation() {
    for flags in [&["--apply"][..], &["--demo", "--yes"], &["--demo"]] {
        assert!(!run(flags).status.success())
    }
}

#[test]
fn command_identity_matches_package() {
    let name = env!("CARGO_PKG_NAME");
    let version = run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout).unwrap().trim(),
        format!("{name} {}", env!("CARGO_PKG_VERSION"))
    );
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains(&format!("{name} --demo"))
    );
}
