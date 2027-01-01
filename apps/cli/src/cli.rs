use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    version,
    about = "Harmion node client",
    after_help = "Request files require an owner-only parent directory and must not exist.\nApp-only interpreter commands require --app-token-file FILE (owner-only 0600 hex token)."
)]
pub(crate) struct Cli {
    /// Node directory, or a name under ~/.local/share/harmion. Defaults to main.
    #[arg(long, value_name = "DIR|NAME")]
    pub node: Option<String>,
    /// OpenSSH public key whose private half is held by ssh-agent, or a private
    /// key file. Defaults to HARMION_OWNER_SSH_KEY, an ssh-agent identity, or ~/.ssh/id_ed25519.pub.
    #[arg(long, value_name = "PATH")]
    pub owner_key: Option<String>,
    /// Connect to a remote node's management socket through SSH instead of a
    /// local node directory. Node operations other than management are local only.
    #[arg(long, value_name = "HOST")]
    pub ssh: Option<String>,
    /// Owner-only 0600 file holding a hex App API access token. Required by the
    /// app-only interpreter commands; local nodes only.
    #[arg(long, global = true, value_name = "FILE")]
    pub app_token_file: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Show third-party licenses bundled with this binary.
    Licenses,
    /// Manage local nodes, identity, capabilities, and permissions.
    Node {
        #[command(subcommand)]
        command: NodeCommand,
    },
    /// Manage owner credentials, enforcement, and recovery.
    Owner {
        #[command(subcommand)]
        command: OwnerCommand,
    },
    /// Manage peers and membership.
    Peer {
        #[command(subcommand)]
        command: PeerCommand,
    },
    /// Run synchronization or read synchronization status.
    #[command(
        args_conflicts_with_subcommands = true,
        subcommand_precedence_over_arg = true
    )]
    Sync {
        #[command(subcommand)]
        command: Option<SyncCommand>,
        /// Peer node ID to synchronize with (shorthand for `sync run ID`).
        #[arg(value_name = "ID")]
        id: Option<String>,
    },
    /// Manage integrated connection requests.
    Connect {
        #[command(subcommand)]
        command: ConnectCommand,
    },
    /// Change application grants.
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
    /// Manage Interpreter providers and invocations.
    Interpreter {
        #[command(subcommand)]
        command: InterpreterCommand,
    },
    /// Read or modify content.
    Content {
        #[command(subcommand)]
        command: ContentCommand,
    },
    /// Open the interactive management TUI.
    Tui {
        /// Initial screen: approvals, nodes, apps, owner, export, or content.
        screen: Option<String>,
    },
    /// List duplicate wiki pages or merge an exact-title duplicate pair.
    Wiki {
        #[command(subcommand)]
        command: WikiCommand,
    },
}

#[derive(Subcommand)]
pub(crate) enum WikiCommand {
    /// List duplicate wiki page titles and aliases.
    #[command(visible_alias = "dups")]
    Duplicates {
        /// Also list approximate title/alias candidates (NFKC, case, whitespace).
        #[arg(long)]
        near: bool,
        /// Print the complete report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Merge one exact-title duplicate page into another.
    Merge {
        /// Source page to delete after its content is merged.
        #[arg(long, value_name = "ID")]
        from: String,
        /// Target page to keep.
        #[arg(long, value_name = "ID")]
        into: String,
        /// Print the merge plan without changing anything.
        #[arg(long, conflicts_with = "request_file")]
        dry_run: bool,
        /// Persist the save-batch request before sending it; an existing file
        /// is replayed with the same request id.
        #[arg(long, value_name = "PATH")]
        request_file: Option<String>,
        /// Resolve differing non-machine attributes explicitly.
        #[arg(long, value_enum)]
        prefer: Option<MergePrefer>,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum MergePrefer {
    Target,
    Source,
}

impl WikiCommand {
    pub fn operation(&self) -> &'static str {
        match self {
            Self::Duplicates { .. } => "wiki-duplicates",
            Self::Merge { .. } => "wiki-merge",
        }
    }

    fn validate(&self) -> std::result::Result<(), &'static str> {
        if let Self::Merge {
            dry_run: false,
            request_file: None,
            ..
        } = self
        {
            return Err("wiki merge requires --dry-run or --request-file");
        }
        Ok(())
    }
}

#[derive(Subcommand)]
pub(crate) enum NodeCommand {
    /// List initialized local node names.
    List,
    /// Read node identity.
    Identity,
    /// Read supported capabilities.
    Capabilities,
    /// Read current permissions.
    Permissions,
}

#[derive(Subcommand)]
pub(crate) enum OwnerCommand {
    /// Show owner credentials, enforcement and recent approvals.
    Status,
    /// Add a backup owner SSH public key (requires an existing owner approval).
    Enroll {
        key: String,
        #[arg(long, default_value = "owner")]
        label: String,
    },
    /// Revoke an owner credential by its ID (requires an existing approval).
    Revoke { credential: String },
    /// Recover ownership with the offline recovery code and a new SSH key.
    Recover {
        /// File holding the one-time recovery code (mode 0600).
        #[arg(long, value_name = "PATH")]
        recovery_code_file: String,
        key: String,
        #[arg(long, default_value = "owner")]
        label: String,
    },
    /// Enable or disable owner enforcement.
    Enforce {
        #[arg(action = clap::ArgAction::Set)]
        enable: bool,
    },
    /// Reissue the offline recovery code and invalidate the old one.
    RotateRecovery,
}

#[derive(Subcommand)]
pub(crate) enum PeerCommand {
    /// List cluster members.
    List,
    /// Join using an owner-verified peer registration.
    Join { path: String },
    /// Join for explicit local owner recovery.
    JoinRecovery { path: String },
    /// Approve a peer registration.
    Approve { path: String },
    /// Export the provisioning manifest for an approved signed-HTTPS peer.
    ProvisionManifest {
        /// Peer registration JSON file, or a harmion-peer:v1:z: code.
        peer: String,
        /// Write the manifest to this file instead of stdout.
        #[arg(long, value_name = "PATH")]
        out: Option<String>,
    },
    /// Retire a peer.
    Retire { id: String },
    /// Dismiss retirement evidence.
    DismissRetirement { id: String },
    /// Confirm retirement evidence.
    ConfirmRetirement { id: String },
    /// Trust a peer for explicit local owner recovery.
    TrustRecoveryPeer { path: String },
}

#[derive(Subcommand)]
pub(crate) enum SyncCommand {
    /// Synchronize with a peer.
    Run {
        /// Peer node ID.
        id: String,
    },
    /// Read historical replication confirmations (owner only; does not contact peers).
    Status {
        /// Check a saved update ID, not a Content ID. Unconfirmed does not mean absent.
        #[arg(long, value_name = "UPDATE_ID")]
        update: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ConnectCommand {
    /// List integrated connection requests.
    List,
    /// Approve or deny an integrated connection request (owner only).
    Approve {
        id: String,
        #[arg(long)]
        deny: bool,
        #[arg(long)]
        replace: bool,
        /// Expected current manifest digest for a replaced approved Provider,
        /// as NAME=DIGEST. Repeatable. When omitted with --replace, the CLI
        /// captures the current approved digests before approval.
        #[arg(long = "expected-manifest-digest", value_name = "NAME=DIGEST")]
        expected_manifest_digests: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum AppCommand {
    /// Change application grants.
    Grants { path: String },
}

#[derive(Subcommand)]
pub(crate) enum InterpreterCommand {
    /// List all Interpreter providers and tombstones (owner only).
    List,
    /// Describe an Interpreter provider by ID (64 hex) or hierarchical name.
    Describe {
        /// Provider ID (64 hex) or hierarchical name such as wiki/2hop.
        target: String,
    },
    /// Register or update this app's interpreter manifest from a JSON file.
    Register { path: String },
    /// Unregister one of this app's Interpreter providers.
    Unregister { id: String },
    /// Approve a pending Interpreter provider (owner only).
    Approve {
        id: String,
        /// Current manifest digest shown by `interpreter list`/`describe`.
        #[arg(long = "expected-manifest-digest", value_name = "DIGEST")]
        expected_manifest_digest: String,
        #[arg(long)]
        replace: bool,
    },
    /// Revoke an Interpreter provider and tombstone its name (owner only).
    Revoke { id: String },
    /// Call an Interpreter using a JSON request file.
    Call { request: String },
    /// Cancel one of this app's interpreter invocations.
    Cancel { id: String },
}

#[derive(Subcommand)]
pub(crate) enum ContentCommand {
    /// Get content.
    Get { id: String },
    /// Create content from a body file.
    Create {
        source: String,
        request_file: String,
        kinds: Vec<String>,
        /// Set initial string attributes as NAMESPACE.KEY=VALUE. Repeatable.
        #[arg(long = "attr", value_name = "NAMESPACE.KEY=VALUE")]
        attrs: Vec<String>,
        /// Set initial typed JSON attributes as NAMESPACE.KEY=JSON. Repeatable.
        #[arg(long = "attr-json", value_name = "NAMESPACE.KEY=JSON")]
        json_attrs: Vec<String>,
    },
    /// Edit content from a body file.
    Edit {
        id: String,
        token: String,
        source: String,
        request_file: String,
    },
    /// Replay a persisted save request.
    Save { path: String },
    /// Restore content, replacing all known fields with the supplied body.
    Restore {
        id: String,
        token: String,
        source: String,
        request_file: String,
    },
    /// Delete content.
    Delete {
        id: String,
        token: String,
        request_file: String,
    },
    /// Keep content against a concurrent deletion.
    Keep {
        id: String,
        token: String,
        request_file: String,
    },
    /// Resolve body versions using a body file.
    Resolve {
        id: String,
        token: String,
        source: String,
        request_file: String,
        #[arg(required = true, num_args = 1..)]
        versions: Vec<String>,
    },
    /// Select existing values from a JSON file.
    Select {
        id: String,
        token: String,
        selections: String,
        request_file: String,
    },
    /// Set, unset, or list attributes using the current content revision.
    Attr {
        #[command(subcommand)]
        command: AttrCommand,
    },
    /// Read content conflicts.
    Conflicts { id: String },
    /// Inspect content history.
    Inspect { id: String },
    /// Export all data into a new owner-only directory.
    Export { path: String },
    /// Read merge inputs or plan a merge.
    Merge {
        #[command(subcommand)]
        command: MergeCommand,
    },
}

#[derive(Subcommand)]
pub(crate) enum AttrCommand {
    /// Set one attribute from the current content revision.
    Set {
        id: String,
        /// Attribute key as NAMESPACE.KEY.
        key: String,
        /// Attribute value; stored as a string unless --json is given.
        value: String,
        /// Parse VALUE as JSON (null, boolean, number, array, or object).
        #[arg(long)]
        json: bool,
        /// Persist the save request at this path; defaults to a 0600 file under the runtime directory.
        request_file: Option<String>,
    },
    /// Remove one attribute from the current content revision.
    Unset {
        id: String,
        /// Attribute key as NAMESPACE.KEY.
        key: String,
        /// Persist the save request at this path; defaults to a 0600 file under the runtime directory.
        request_file: Option<String>,
    },
    /// List the current attributes as JSON.
    List { id: String },
}

#[derive(Subcommand)]
pub(crate) enum MergeCommand {
    /// Read merge inputs.
    Base {
        id: String,
        token: String,
        left: String,
        right: String,
        base: Option<String>,
    },
    /// Plan a merge.
    Plan {
        id: String,
        token: String,
        left: String,
        right: String,
        base: Option<String>,
    },
}

impl Command {
    pub fn operation(&self) -> &'static str {
        match self {
            Self::Licenses => "licenses",
            Self::Node { command } => command.operation(),
            Self::Owner { command } => command.operation(),
            Self::Peer { command } => command.operation(),
            Self::Sync { command, .. } => match command {
                Some(SyncCommand::Status { .. }) => "sync-status",
                _ => "sync",
            },
            Self::Connect { command } => command.operation(),
            Self::App { command } => command.operation(),
            Self::Interpreter { command } => command.operation(),
            Self::Content { command } => command.operation(),
            Self::Tui { .. } => "tui",
            Self::Wiki { command } => command.operation(),
        }
    }

    /// Reject `sync` without either a positional ID or a subcommand.
    pub fn validate(&self) -> std::result::Result<(), &'static str> {
        if let Self::Sync {
            command: None,
            id: None,
        } = self
        {
            return Err("sync requires a peer ID, `sync run ID`, or `sync status`");
        }
        if let Self::Wiki { command } = self {
            command.validate()?;
        }
        Ok(())
    }

    pub fn is_app_only(&self) -> bool {
        matches!(
            self,
            Self::Interpreter {
                command: InterpreterCommand::Register { .. }
                    | InterpreterCommand::Unregister { .. }
                    | InterpreterCommand::Call { .. }
                    | InterpreterCommand::Cancel { .. }
            }
        )
    }
}

impl NodeCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::List => "node",
            Self::Identity => "identity",
            Self::Capabilities => "capabilities",
            Self::Permissions => "permissions",
        }
    }
}

impl OwnerCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::Status => "owner-status",
            Self::Enroll { .. } => "owner-enroll",
            Self::Revoke { .. } => "owner-revoke",
            Self::Recover { .. } => "owner-recover",
            Self::Enforce { .. } => "owner-enforce",
            Self::RotateRecovery => "owner-rotate-recovery",
        }
    }
}

impl PeerCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::List => "members",
            Self::Join { .. } => "join",
            Self::JoinRecovery { .. } => "join-recovery",
            Self::Approve { .. } => "approve",
            Self::ProvisionManifest { .. } => "provision-manifest",
            Self::Retire { .. } => "retire",
            Self::DismissRetirement { .. } => "dismiss-retirement",
            Self::ConfirmRetirement { .. } => "confirm-retirement",
            Self::TrustRecoveryPeer { .. } => "trust-recovery-peer",
        }
    }
}

impl ConnectCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::List => "connect-list",
            Self::Approve { .. } => "connect-approve",
        }
    }
}

impl AppCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::Grants { .. } => "change-grants",
        }
    }
}

impl InterpreterCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::List => "interpreter-list",
            Self::Describe { .. } => "interpreter-describe",
            Self::Register { .. } => "interpreter-register",
            Self::Unregister { .. } => "interpreter-unregister",
            Self::Approve { .. } => "interpreter-approve",
            Self::Revoke { .. } => "interpreter-revoke",
            Self::Call { .. } => "interpreter-call",
            Self::Cancel { .. } => "interpreter-cancel",
        }
    }
}

impl ContentCommand {
    fn operation(&self) -> &'static str {
        match self {
            Self::Get { .. } => "get",
            Self::Create { .. } => "create",
            Self::Edit { .. } => "edit",
            Self::Save { .. } => "save",
            Self::Restore { .. } => "restore",
            Self::Delete { .. } => "delete",
            Self::Keep { .. } => "keep",
            Self::Resolve { .. } => "resolve",
            Self::Select { .. } => "select",
            Self::Attr { command } => match command {
                AttrCommand::Set { .. } => "attr-set",
                AttrCommand::Unset { .. } => "attr-unset",
                AttrCommand::List { .. } => "attr-list",
            },
            Self::Conflicts { .. } => "conflicts",
            Self::Inspect { .. } => "inspect",
            Self::Export { .. } => "export",
            Self::Merge { command } => match command {
                MergeCommand::Base { .. } => "merge-base",
                MergeCommand::Plan { .. } => "merge-plan",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(
            ["harmion", "--node", "node"]
                .into_iter()
                .chain(arguments.iter().copied()),
        )
    }

    #[test]
    fn node_subcommands_cover_list_identity_capabilities_and_permissions() {
        assert!(matches!(
            parse(&["node", "list"]).unwrap().command,
            Command::Node {
                command: NodeCommand::List
            }
        ));
        for (arguments, operation) in [
            (&["node", "identity"][..], "identity"),
            (&["node", "capabilities"][..], "capabilities"),
            (&["node", "permissions"][..], "permissions"),
        ] {
            let cli = parse(arguments).unwrap();
            assert_eq!(cli.command.operation(), operation);
        }
        assert!(matches!(
            parse(&["node", "identity"]).unwrap().command,
            Command::Node {
                command: NodeCommand::Identity
            }
        ));
        assert!(parse(&["node"]).is_err());
        assert!(parse(&["identity"]).is_err());
    }

    #[test]
    fn owner_subcommands_keep_their_arguments() {
        let cli = parse(&["owner", "status"]).unwrap();
        assert_eq!(cli.command.operation(), "owner-status");
        let cli = parse(&["owner", "enroll", "/tmp/key.pub", "--label", "backup"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Owner {
                command: OwnerCommand::Enroll { ref key, ref label }
            } if key == "/tmp/key.pub" && label == "backup"
        ));
        let cli = parse(&["owner", "revoke", "credential"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Owner {
                command: OwnerCommand::Revoke { ref credential }
            } if credential == "credential"
        ));
        let cli = parse(&[
            "owner",
            "recover",
            "--recovery-code-file",
            "/tmp/code",
            "/tmp/new.pub",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Owner {
                command: OwnerCommand::Recover {
                    ref recovery_code_file,
                    ref key,
                    ref label,
                }
            } if recovery_code_file == "/tmp/code" && key == "/tmp/new.pub" && label == "owner"
        ));
        assert!(matches!(
            parse(&["owner", "enforce", "true"]).unwrap().command,
            Command::Owner {
                command: OwnerCommand::Enforce { enable: true }
            }
        ));
        assert!(matches!(
            parse(&["owner", "enforce", "false"]).unwrap().command,
            Command::Owner {
                command: OwnerCommand::Enforce { enable: false }
            }
        ));
        assert!(parse(&["owner", "enforce"]).is_err());
        assert!(parse(&["owner", "enforce", "maybe"]).is_err());
        let cli = parse(&["owner", "rotate-recovery"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Owner {
                command: OwnerCommand::RotateRecovery
            }
        ));
        assert_eq!(cli.command.operation(), "owner-rotate-recovery");
        assert!(parse(&["owner", "rotate-recovery", "extra"]).is_err());
        assert!(parse(&["owner-status"]).is_err());
    }

    #[test]
    fn peer_subcommands_keep_their_operations() {
        for (arguments, operation) in [
            (&["peer", "list"][..], "members"),
            (&["peer", "join", "peer.json"][..], "join"),
            (&["peer", "join-recovery", "peer.json"][..], "join-recovery"),
            (&["peer", "approve", "peer.json"][..], "approve"),
            (&["peer", "retire", "id"][..], "retire"),
            (
                &["peer", "dismiss-retirement", "id"][..],
                "dismiss-retirement",
            ),
            (
                &["peer", "confirm-retirement", "id"][..],
                "confirm-retirement",
            ),
            (
                &["peer", "trust-recovery-peer", "peer.json"][..],
                "trust-recovery-peer",
            ),
        ] {
            let cli = parse(arguments).unwrap();
            assert_eq!(cli.command.operation(), operation, "{arguments:?}");
        }
        let cli = parse(&["peer", "list"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Peer {
                command: PeerCommand::List
            }
        ));
        assert!(parse(&["members"]).is_err());
    }

    #[test]
    fn provision_manifest_accepts_a_file_or_code_and_optional_output() {
        let cli = parse(&["peer", "provision-manifest", "peer.json"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Peer {
                command: PeerCommand::ProvisionManifest { out: None, .. }
            }
        ));
        let cli = parse(&[
            "peer",
            "provision-manifest",
            "harmion-peer:v1:z:abc",
            "--out",
            "manifest.json",
        ])
        .unwrap();
        let Command::Peer {
            command: PeerCommand::ProvisionManifest { peer, out },
        } = cli.command
        else {
            panic!("expected provision-manifest")
        };
        assert_eq!(peer, "harmion-peer:v1:z:abc");
        assert_eq!(out.as_deref(), Some("manifest.json"));
        assert!(parse(&["peer", "provision-manifest", "peer", "extra"]).is_err());
        assert!(parse(&["provision-manifest", "peer.json"]).is_err());
    }

    #[test]
    fn sync_supports_shorthand_run_and_status() {
        let cli = parse(&["sync", "peer-id"]).unwrap();
        assert_eq!(cli.command.operation(), "sync");
        assert!(matches!(
            cli.command,
            Command::Sync {
                command: None,
                id: Some(ref id)
            } if id == "peer-id"
        ));
        let cli = parse(&["sync", "run", "peer-id"]).unwrap();
        assert_eq!(cli.command.operation(), "sync");
        assert!(matches!(
            cli.command,
            Command::Sync {
                command: Some(SyncCommand::Run { ref id }),
                id: None,
            } if id == "peer-id"
        ));
        let cli = parse(&["sync", "status"]).unwrap();
        assert_eq!(cli.command.operation(), "sync-status");
        assert!(matches!(
            cli.command,
            Command::Sync {
                command: Some(SyncCommand::Status { update: None }),
                id: None,
            }
        ));
        let cli = parse(&["sync", "status", "--update", "update-id"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Sync {
                command: Some(SyncCommand::Status { update: Some(ref id) }),
                ..
            } if id == "update-id"
        ));
        assert!(parse(&["sync", "status", "content-id"]).is_err());
        assert!(parse(&["sync", "status", "--update"]).is_err());
        let cli = parse(&["sync"]).unwrap();
        assert!(cli.command.validate().is_err());
        assert!(parse(&["sync", "run"]).is_err());
        assert!(parse(&["sync-status"]).is_err());
    }

    #[test]
    fn connect_app_and_interpreter_subcommands_parse() {
        assert!(matches!(
            parse(&["connect", "list"]).unwrap().command,
            Command::Connect {
                command: ConnectCommand::List
            }
        ));
        let cli = parse(&[
            "connect",
            "approve",
            "id",
            "--deny",
            "--replace",
            "--expected-manifest-digest",
            "wiki/outline=abcd",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Connect {
                command: ConnectCommand::Approve {
                    ref id,
                    deny: true,
                    replace: true,
                    ref expected_manifest_digests,
                }
            } if id == "id"
                && expected_manifest_digests == &["wiki/outline=abcd".to_owned()]
        ));
        assert!(matches!(
            parse(&["app", "grants", "grants.json"]).unwrap().command,
            Command::App {
                command: AppCommand::Grants { ref path }
            } if path == "grants.json"
        ));
        assert_eq!(
            parse(&["app", "grants", "grants.json"])
                .unwrap()
                .command
                .operation(),
            "change-grants"
        );

        assert_eq!(
            parse(&["interpreter", "list"]).unwrap().command.operation(),
            "interpreter-list"
        );
        let cli = parse(&["interpreter", "describe", "wiki/2hop"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Describe { ref target }
            } if target == "wiki/2hop"
        ));
        assert!(parse(&["interpreter", "approve", "id"]).is_err());
        let cli = parse(&[
            "interpreter",
            "approve",
            "id",
            "--expected-manifest-digest",
            "abcd",
            "--replace",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Approve {
                    ref id,
                    ref expected_manifest_digest,
                    replace: true,
                }
            } if id == "id" && expected_manifest_digest == "abcd"
        ));
        let cli = parse(&["interpreter", "register", "manifest.json"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Register { ref path }
            } if path == "manifest.json"
        ));
        assert!(cli.command.is_app_only());
        let cli = parse(&["interpreter", "unregister", "id"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Unregister { ref id }
            } if id == "id"
        ));
        assert_eq!(cli.command.operation(), "interpreter-unregister");
        assert!(cli.command.is_app_only());
        let cli = parse(&["interpreter", "revoke", "id"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Revoke { ref id }
            } if id == "id"
        ));
        assert_eq!(cli.command.operation(), "interpreter-revoke");
        assert!(!cli.command.is_app_only());
        let cli = parse(&["interpreter", "call", "call.json"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Call { ref request }
            } if request == "call.json"
        ));
        assert!(cli.command.is_app_only());
        let cli = parse(&["interpreter", "cancel", "id"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Cancel { ref id }
            } if id == "id"
        ));
        assert!(cli.command.is_app_only());
        assert!(parse(&["interpreter"]).is_err());
        assert!(parse(&["interpreter", "describe"]).is_err());
        assert!(parse(&["interpreter", "cancel", "id", "extra"]).is_err());
    }

    #[test]
    fn content_subcommands_validate_versions_and_merge_bases() {
        assert!(matches!(
            parse(&["content", "get", "id"]).unwrap().command,
            Command::Content {
                command: ContentCommand::Get { ref id }
            } if id == "id"
        ));
        assert!(matches!(
            parse(&["content", "create", "body", "request", "note"])
                .unwrap()
                .command,
            Command::Content {
                command: ContentCommand::Create {
                    ref source,
                    ref request_file,
                    ref kinds,
                    ref attrs,
                    ref json_attrs,
                }
            } if source == "body"
                && request_file == "request"
                && kinds == &["note".to_owned()]
                && attrs.is_empty()
                && json_attrs.is_empty()
        ));
        assert!(matches!(
            parse(&[
                "content",
                "create",
                "body",
                "request",
                "--attr",
                "wiki.title=Page",
                "--attr-json",
                "user.count=2",
            ])
            .unwrap()
            .command,
            Command::Content {
                command: ContentCommand::Create {
                    ref attrs,
                    ref json_attrs,
                    ..
                }
            } if attrs == &["wiki.title=Page".to_owned()]
                && json_attrs == &["user.count=2".to_owned()]
        ));
        assert!(matches!(
            parse(&["content", "save", "request"]).unwrap().command,
            Command::Content {
                command: ContentCommand::Save { ref path }
            } if path == "request"
        ));
        assert!(parse(&["content", "resolve", "id", "token", "body", "request"]).is_err());
        let cli = parse(&[
            "content", "resolve", "id", "token", "body", "request", "v2", "v1",
        ])
        .unwrap();
        let Command::Content {
            command: ContentCommand::Resolve { versions, .. },
        } = cli.command
        else {
            panic!("expected resolve")
        };
        assert_eq!(versions, ["v2", "v1"]);
        assert!(matches!(
            parse(&["content", "edit", "id", "token", "body", "request"])
                .unwrap()
                .command,
            Command::Content {
                command: ContentCommand::Edit { .. }
            }
        ));
        for operation in ["base", "plan"] {
            let no_base = [
                "content", "merge", operation, "id", "token", "left", "right",
            ];
            assert!(parse(&no_base).is_ok());
            let with_base = [
                "content", "merge", operation, "id", "token", "left", "right", "base",
            ];
            assert!(parse(&with_base).is_ok());
            let extra = [
                "content", "merge", operation, "id", "token", "left", "right", "base", "extra",
            ];
            assert!(parse(&extra).is_err());
        }
        let cli = parse(&["content", "merge", "base", "id", "token", "l", "r"]).unwrap();
        assert_eq!(cli.command.operation(), "merge-base");
        let cli = parse(&["content", "merge", "plan", "id", "token", "l", "r"]).unwrap();
        assert_eq!(cli.command.operation(), "merge-plan");
        assert!(matches!(
            parse(&["content", "export", "path"]).unwrap().command,
            Command::Content {
                command: ContentCommand::Export { ref path }
            } if path == "path"
        ));
        assert!(parse(&["get", "id"]).is_err());
        assert!(parse(&["merge-base", "id"]).is_err());
    }

    #[test]
    fn content_attr_subcommands_parse_keys_values_and_request_files() {
        let cli = parse(&[
            "content",
            "attr",
            "set",
            "id",
            "wiki.daily-ext-date",
            "2026-12-03",
            "request",
        ])
        .unwrap();
        assert_eq!(cli.command.operation(), "attr-set");
        assert!(matches!(
            cli.command,
            Command::Content {
                command: ContentCommand::Attr {
                    command: AttrCommand::Set {
                        ref id,
                        ref key,
                        ref value,
                        json: false,
                        ref request_file,
                    }
                }
            } if id == "id"
                && key == "wiki.daily-ext-date"
                && value == "2026-12-03"
                && request_file.as_deref() == Some("request")
        ));

        let cli = parse(&["content", "attr", "set", "--json", "id", "user.count", "2"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Content {
                command: ContentCommand::Attr {
                    command: AttrCommand::Set {
                        json: true,
                        ref request_file,
                        ..
                    }
                }
            } if request_file.is_none()
        ));

        let cli = parse(&[
            "content",
            "attr",
            "unset",
            "id",
            "wiki.daily-ext-date",
            "request",
        ])
        .unwrap();
        assert_eq!(cli.command.operation(), "attr-unset");
        assert!(matches!(
            cli.command,
            Command::Content {
                command: ContentCommand::Attr {
                    command: AttrCommand::Unset {
                        ref id,
                        ref key,
                        ref request_file,
                    }
                }
            } if id == "id"
                && key == "wiki.daily-ext-date"
                && request_file.as_deref() == Some("request")
        ));

        let cli = parse(&["content", "attr", "list", "id"]).unwrap();
        assert_eq!(cli.command.operation(), "attr-list");
        assert!(matches!(
            cli.command,
            Command::Content {
                command: ContentCommand::Attr {
                    command: AttrCommand::List { ref id }
                }
            } if id == "id"
        ));

        assert!(parse(&["content", "attr", "set", "id", "wiki.key"]).is_err());
        assert!(parse(&["content", "attr", "unset", "id"]).is_err());
        assert!(parse(&["content", "attr", "list"]).is_err());
        assert!(parse(&["content", "attr"]).is_err());
    }

    #[test]
    fn app_token_file_is_a_global_option() {
        let cli = parse(&[
            "--app-token-file",
            "token",
            "interpreter",
            "call",
            "call.json",
        ])
        .unwrap();
        assert_eq!(cli.app_token_file.as_deref(), Some("token"));
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Call { ref request }
            } if request == "call.json"
        ));
        let cli = parse(&[
            "interpreter",
            "register",
            "manifest.json",
            "--app-token-file",
            "token",
        ])
        .unwrap();
        assert_eq!(cli.app_token_file.as_deref(), Some("token"));
        assert!(matches!(
            cli.command,
            Command::Interpreter {
                command: InterpreterCommand::Register { ref path }
            } if path == "manifest.json"
        ));
    }

    #[test]
    fn wiki_commands_parse_and_require_one_merge_mode() {
        assert!(matches!(
            parse(&["wiki", "duplicates", "--near", "--json"])
                .unwrap()
                .command,
            Command::Wiki {
                command: WikiCommand::Duplicates {
                    near: true,
                    json: true
                }
            }
        ));
        assert!(matches!(
            parse(&["wiki", "dups"]).unwrap().command,
            Command::Wiki {
                command: WikiCommand::Duplicates {
                    near: false,
                    json: false
                }
            }
        ));
        assert!(matches!(
            parse(&["wiki", "merge", "--from", "a", "--into", "b", "--dry-run",])
                .unwrap()
                .command,
            Command::Wiki {
                command: WikiCommand::Merge {
                    dry_run: true,
                    request_file: None,
                    prefer: None,
                    ..
                }
            }
        ));
        assert!(matches!(
            parse(&[
                "wiki",
                "merge",
                "--from",
                "a",
                "--into",
                "b",
                "--request-file",
                "req",
                "--prefer",
                "source",
            ])
            .unwrap()
            .command,
            Command::Wiki {
                command: WikiCommand::Merge {
                    dry_run: false,
                    request_file: Some(_),
                    prefer: Some(MergePrefer::Source),
                    ..
                }
            }
        ));
        assert!(
            parse(&[
                "wiki",
                "merge",
                "--from",
                "a",
                "--into",
                "b",
                "--dry-run",
                "--request-file",
                "req",
            ])
            .is_err()
        );
        let cli = parse(&["wiki", "merge", "--from", "a", "--into", "b"]).unwrap();
        assert!(cli.command.validate().is_err());
    }

    #[test]
    fn licenses_and_tui_are_top_level_commands() {
        let cli = Cli::try_parse_from(["harmion", "licenses"]).unwrap();
        assert!(cli.node.is_none());
        assert!(matches!(cli.command, Command::Licenses));
        let cli = Cli::try_parse_from(["harmion", "tui", "approvals"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Tui { screen: Some(ref screen) } if screen == "approvals"
        ));
    }

    #[test]
    fn help_and_argument_errors_do_not_require_a_node_directory() {
        assert_eq!(
            Cli::try_parse_from(["harmion", "--help"])
                .err()
                .unwrap()
                .kind(),
            clap::error::ErrorKind::DisplayHelp
        );
        assert_eq!(
            parse(&["content", "edit", "id"]).err().unwrap().kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            parse(&["unknown"]).err().unwrap().kind(),
            clap::error::ErrorKind::InvalidSubcommand
        );
        let cli = Cli::try_parse_from(["harmion", "node", "identity"]).unwrap();
        assert!(cli.node.is_none());
        assert!(matches!(
            Cli::try_parse_from(["harmion", "node", "list"])
                .unwrap()
                .command,
            Command::Node { .. }
        ));
    }
}
