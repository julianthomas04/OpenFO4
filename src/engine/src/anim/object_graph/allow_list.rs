//! The behavior graphs that placed objects run. A model engages a graph only when the install's
//! index names one of these projects for it; every other object keeps playing its clips by name.

/// Graph project paths in the index's form (lower case, `/` separated, `.hkx`). Stage 1 of the
/// world-object behavior graphs: the spouse cryo pod's `StagesCycle`.
pub const ALLOWED_PROJECTS: &[&str] = &["genericbehaviors/stagescycle/stagescycle.hkx"];

/// The first of `projects` that is on the allow-list.
pub fn allowed_project(projects: &[String]) -> Option<&str> {
    projects
        .iter()
        .map(String::as_str)
        .find(|project| ALLOWED_PROJECTS.contains(project))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allow_list_holds_exactly_the_stage_one_graph() {
        assert_eq!(
            ALLOWED_PROJECTS,
            ["genericbehaviors/stagescycle/stagescycle.hkx"]
        );
    }

    #[test]
    fn the_player_pod_graph_is_not_allowed_yet() {
        assert_eq!(
            allowed_project(&["furniture/cryopod/cryopod01.hkx".to_owned()]),
            None
        );
    }

    #[test]
    fn a_model_naming_an_allowed_project_among_others_engages_that_one() {
        let projects = [
            "furniture/other.hkx".to_owned(),
            "genericbehaviors/stagescycle/stagescycle.hkx".to_owned(),
        ];
        assert_eq!(
            allowed_project(&projects),
            Some("genericbehaviors/stagescycle/stagescycle.hkx")
        );
    }

    #[test]
    fn the_allow_list_matches_the_project_exactly_not_by_case_or_prefix() {
        let near_misses = [
            "GenericBehaviors/StagesCycle/StagesCycle.hkx".to_owned(),
            "genericbehaviors/stagescycle/stagescycle.hkx.bak".to_owned(),
        ];
        assert_eq!(allowed_project(&near_misses), None);
    }
}
