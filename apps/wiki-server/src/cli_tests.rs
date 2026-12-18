use super::*;

fn connect_command(args: &[&str]) -> Command {
    let mut argv = vec!["wiki-server", "connect", "--node", "/tmp/harmion-test-node"];
    argv.extend_from_slice(args);
    let cli = Cli::try_parse_from(argv).expect("connect arguments parse");
    cli.command
}

#[test]
fn connect_parses_the_provider_options() {
    let Command::Connect {
        provider_name,
        no_provider,
        provide_name,
        no_provide,
        ..
    } = connect_command(&[])
    else {
        panic!("expected connect");
    };
    assert_eq!(provider_name, None);
    assert!(!no_provider);
    assert!(provide_name.is_empty());
    assert!(!no_provide);

    let Command::Connect {
        provider_name,
        no_provider,
        provide_name,
        ..
    } = connect_command(&[
        "--provider-name",
        "wiki/transclude",
        "--provide-name",
        "wiki/outline",
    ])
    else {
        panic!("expected connect");
    };
    assert_eq!(provider_name.as_deref(), Some("wiki/transclude"));
    assert!(!no_provider);
    assert_eq!(provide_name, ["wiki/outline"]);

    let Command::Connect {
        no_provider,
        no_provide,
        ..
    } = connect_command(&["--no-provider", "--no-provide"])
    else {
        panic!("expected connect");
    };
    assert!(no_provider);
    assert!(no_provide);
}

#[test]
fn no_provider_conflicts_with_an_explicit_provider_name() {
    assert!(
        Cli::try_parse_from([
            "wiki-server",
            "connect",
            "--node",
            "/tmp/harmion-test-node",
            "--no-provider",
            "--provider-name",
            "wiki/outline",
        ])
        .is_err()
    );
}
