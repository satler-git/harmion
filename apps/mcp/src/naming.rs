//! Deterministic Interpreter-name to MCP-tool-name mapping.
//!
//! Interpreter names are hierarchical (`<segment>(/<segment>)+`). MCP tool
//! names are `interp_` plus the name with `/` replaced by `__`. Because a
//! segment may itself contain `_`, distinct Interpreter names can still map to
//! the same MCP tool name (`a/b__c` and `a__b/c`). Collisions, over-long names
//! and reserved `harmion_*` names are excluded fail-closed: every colliding
//! entry is dropped and reported, never silently overwritten.

use harmion_client::protocol::interpreter::validate_provider_name;

/// Prefix of every dynamically generated Interpreter tool name.
pub const INTERP_TOOL_PREFIX: &str = "interp_";
/// Maximum length of an MCP tool name in bytes.
pub const MAX_TOOL_NAME_BYTES: usize = 128;
/// Names reserved for the built-in Harmion tools. Dynamic tools must never
/// collide with these names or any other `harmion_*` name.
pub const STANDARD_TOOL_NAMES: [&str; 7] = [
    "harmion_search",
    "harmion_get",
    "harmion_get_many",
    "harmion_query",
    "harmion_create",
    "harmion_edit",
    "harmion_delete",
];

/// Why an Interpreter name was not exposed as an MCP tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NamingExclusionKind {
    InvalidName,
    TooLong,
    Reserved,
    Collision,
}

/// One excluded Interpreter name and the reason it was excluded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamingExclusion {
    pub interpreter_name: String,
    /// Candidate tool name when one could be computed.
    pub tool_name: Option<String>,
    pub kind: NamingExclusionKind,
}

/// A group of Interpreter names that mapped to the same MCP tool name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamingCollision {
    pub tool_name: String,
    /// Distinct colliding Interpreter names, sorted.
    pub interpreter_names: Vec<String>,
}

/// One accepted Interpreter name to MCP tool name mapping.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NameAssignment {
    pub interpreter_name: String,
    pub tool_name: String,
}

/// Result of assigning MCP tool names to a set of Interpreter names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamingOutcome {
    /// Accepted mappings, sorted by `(tool_name, interpreter_name)`.
    pub assignments: Vec<NameAssignment>,
    /// Every excluded Interpreter name, sorted by `interpreter_name`.
    pub exclusions: Vec<NamingExclusion>,
    /// Collision groups, sorted by `tool_name`.
    pub collisions: Vec<NamingCollision>,
}

/// Whether a tool name is reserved for the built-in `harmion_*` tools.
pub fn is_reserved_tool_name(tool_name: &str) -> bool {
    tool_name.starts_with("harmion_") || STANDARD_TOOL_NAMES.contains(&tool_name)
}

/// Convert one valid Interpreter name to its candidate MCP tool name.
///
/// Returns `Err` with the exclusion kind and the candidate tool name when one
/// could be computed. Validity of the Interpreter name is checked first.
pub fn convert_name(
    interpreter_name: &str,
) -> Result<String, (NamingExclusionKind, Option<String>)> {
    if validate_provider_name(interpreter_name).is_err() {
        return Err((NamingExclusionKind::InvalidName, None));
    }
    let tool_name = format!(
        "{INTERP_TOOL_PREFIX}{}",
        interpreter_name.replace('/', "__")
    );
    classify_tool_name(tool_name)
}

fn classify_tool_name(tool_name: String) -> Result<String, (NamingExclusionKind, Option<String>)> {
    if tool_name.len() > MAX_TOOL_NAME_BYTES {
        return Err((NamingExclusionKind::TooLong, Some(tool_name)));
    }
    if !tool_name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err((NamingExclusionKind::InvalidName, Some(tool_name)));
    }
    if is_reserved_tool_name(&tool_name) {
        return Err((NamingExclusionKind::Reserved, Some(tool_name)));
    }
    Ok(tool_name)
}

/// Map a set of Interpreter names to MCP tool names, fail-closed on conflicts.
///
/// All colliding entries are excluded (never just one, so the result does not
/// depend on input order). The returned ordering is deterministic: input order
/// is irrelevant.
pub fn assign_tool_names<I, S>(names: I) -> NamingOutcome
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let names: Vec<String> = names
        .into_iter()
        .map(|name| name.as_ref().to_owned())
        .collect();
    let mut exclusions = Vec::new();
    let mut groups: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for interpreter_name in names {
        match convert_name(&interpreter_name) {
            Ok(tool_name) => groups.entry(tool_name).or_default().push(interpreter_name),
            Err((kind, tool_name)) => exclusions.push(NamingExclusion {
                interpreter_name,
                tool_name,
                kind,
            }),
        }
    }
    let mut assignments = Vec::new();
    let mut collisions = Vec::new();
    for (tool_name, interpreter_names) in groups {
        if interpreter_names.len() == 1 {
            assignments.push(NameAssignment {
                interpreter_name: interpreter_names[0].clone(),
                tool_name,
            });
            continue;
        }
        let distinct: std::collections::BTreeSet<String> =
            interpreter_names.iter().cloned().collect();
        collisions.push(NamingCollision {
            tool_name: tool_name.clone(),
            interpreter_names: distinct.iter().cloned().collect(),
        });
        for interpreter_name in distinct {
            exclusions.push(NamingExclusion {
                interpreter_name,
                tool_name: Some(tool_name.clone()),
                kind: NamingExclusionKind::Collision,
            });
        }
    }
    assignments.sort();
    exclusions.sort_by(|left, right| {
        left.interpreter_name
            .cmp(&right.interpreter_name)
            .then_with(|| left.tool_name.cmp(&right.tool_name))
            .then_with(|| left.kind.cmp(&right.kind))
    });
    collisions.sort_by(|left, right| left.tool_name.cmp(&right.tool_name));
    NamingOutcome {
        assignments,
        exclusions,
        collisions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_hierarchical_names() {
        let outcome = assign_tool_names(["wiki/links", "wiki/graph/2hop"]);
        assert!(outcome.exclusions.is_empty());
        assert!(outcome.collisions.is_empty());
        assert_eq!(
            outcome.assignments,
            vec![
                NameAssignment {
                    interpreter_name: "wiki/graph/2hop".to_owned(),
                    tool_name: "interp_wiki__graph__2hop".to_owned(),
                },
                NameAssignment {
                    interpreter_name: "wiki/links".to_owned(),
                    tool_name: "interp_wiki__links".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn colliding_names_are_all_excluded_deterministically() {
        let forward = assign_tool_names(["a/b__c", "a__b/c", "wiki/links"]);
        let reverse = assign_tool_names(["wiki/links", "a__b/c", "a/b__c"]);
        assert_eq!(forward, reverse, "input order must not decide the winner");

        assert_eq!(
            forward.assignments,
            vec![NameAssignment {
                interpreter_name: "wiki/links".to_owned(),
                tool_name: "interp_wiki__links".to_owned(),
            }]
        );
        assert_eq!(
            forward.collisions,
            vec![NamingCollision {
                tool_name: "interp_a__b__c".to_owned(),
                interpreter_names: vec!["a/b__c".to_owned(), "a__b/c".to_owned()],
            }]
        );
        assert_eq!(forward.exclusions.len(), 2);
        assert!(forward.exclusions.iter().all(|exclusion| {
            exclusion.kind == NamingExclusionKind::Collision
                && exclusion.tool_name.as_deref() == Some("interp_a__b__c")
        }));
    }

    #[test]
    fn single_underscore_collision_pair_is_not_confused_with_separator() {
        // Under `/` -> `__` these remain distinct; the detector only excludes
        // names that actually map to the same MCP tool name.
        let outcome = assign_tool_names(["a/b_c", "a_b/c"]);
        assert!(outcome.exclusions.is_empty());
        let mut tools: Vec<_> = outcome
            .assignments
            .iter()
            .map(|assignment| assignment.tool_name.as_str())
            .collect();
        tools.sort();
        assert_eq!(tools, vec!["interp_a__b_c", "interp_a_b__c"]);
    }

    #[test]
    fn enforces_the_128_byte_limit() {
        // `/` expands to `__`, so 120 input bytes become 7 + 120 + 1 = 128.
        let at_limit = format!("a/{}", "b".repeat(118));
        assert_eq!(convert_name(&at_limit).unwrap().len(), MAX_TOOL_NAME_BYTES);

        let too_long = format!("a/{}", "b".repeat(119));
        let outcome = assign_tool_names([at_limit, too_long.clone()]);
        assert_eq!(outcome.assignments.len(), 1);
        assert_eq!(
            outcome.exclusions,
            vec![NamingExclusion {
                interpreter_name: too_long,
                tool_name: Some(format!("interp_a__{}", "b".repeat(119))),
                kind: NamingExclusionKind::TooLong,
            }]
        );
    }

    #[test]
    fn dynamic_names_never_collide_with_harmion_reserved_names() {
        let outcome = assign_tool_names([
            "harmion/search",
            "harmion/get",
            "harmion_create/x",
            "wiki/links",
        ]);
        assert!(outcome.exclusions.is_empty());
        for assignment in &outcome.assignments {
            assert!(!is_reserved_tool_name(&assignment.tool_name));
            assert!(!STANDARD_TOOL_NAMES.contains(&assignment.tool_name.as_str()));
        }
        assert_eq!(
            convert_name("harmion/search").unwrap(),
            "interp_harmion__search"
        );
        // The reserved-name check is defensive even if the prefix changes.
        assert!(matches!(
            classify_tool_name("harmion_search".to_owned()),
            Err((NamingExclusionKind::Reserved, Some(_)))
        ));
        assert!(matches!(
            classify_tool_name("harmion_custom".to_owned()),
            Err((NamingExclusionKind::Reserved, Some(_)))
        ));
    }

    #[test]
    fn rejects_invalid_interpreter_names() {
        let outcome = assign_tool_names(["single", "Bad/Name", "a//b", ""]);
        assert!(outcome.assignments.is_empty());
        assert_eq!(outcome.exclusions.len(), 4);
        assert!(
            outcome
                .exclusions
                .iter()
                .all(|exclusion| exclusion.kind == NamingExclusionKind::InvalidName)
        );
    }
}
