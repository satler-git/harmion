//! Shared logging initialization for the native Harmion binaries.

use tracing_subscriber::EnvFilter;

/// Installs the process-wide tracing subscriber on stderr.
///
/// `RUST_LOG` wins when it is set and parses. Otherwise the caller's
/// service-specific default filter is used; unmatched targets remain at
/// `ERROR`, so dependency info/debug output stays quiet.
///
/// A second call is harmless: the failure is reported on stderr instead of
/// panicking, which keeps tests and embedded entry points from aborting.
pub fn init(default_filter: &str) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| default_filter_from_str(default_filter));
    if let Err(error) = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init()
    {
        eprintln!("harmion-logging: cannot install subscriber: {error}");
    }
}

fn default_filter_from_str(default_filter: &str) -> EnvFilter {
    EnvFilter::new(default_filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_filters_parse_into_target_directives() {
        for (filter, targets) in [
            (
                "harmiond=info,harmion_runtime=info,harmion_net_native=info",
                [
                    "harmiond=info",
                    "harmion_runtime=info",
                    "harmion_net_native=info",
                ]
                .as_slice(),
            ),
            ("wiki_server=info", ["wiki_server=info"].as_slice()),
            ("harmion_mcp=info", ["harmion_mcp=info"].as_slice()),
            ("wiki_gui=warn", ["wiki_gui=warn"].as_slice()),
            ("mote_hud=warn", ["mote_hud=warn"].as_slice()),
        ] {
            let rendered = default_filter_from_str(filter).to_string();
            for target in targets {
                assert!(
                    rendered.contains(target),
                    "filter {filter:?} rendered as {rendered:?}, missing {target:?}"
                );
            }
        }
    }

    #[test]
    fn repeated_init_does_not_panic() {
        init("harmion_logging=info");
        init("harmion_logging=info");
    }
}
