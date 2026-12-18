use std::collections::HashSet;

use super::subgraph::{Perspective, Role, Subgraph, SubgraphParseError};
use crate::assets::db::DbClient;

#[derive(Debug, thiserror::Error)]
pub enum SubgraphError {
    #[error("subgraph data of race '{race}': {source:#}")]
    Database { race: String, source: anyhow::Error },
    #[error("race '{race}': {source}")]
    Row {
        race: String,
        source: SubgraphParseError,
    },
    #[error("the template races of race '{race}' form a cycle at '{at}'")]
    TemplateCycle { race: String, at: String },
}

/// What the actor does, which decides the role and the target keywords a subgraph is matched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Situation<'a> {
    /// Nothing in hand.
    Unarmed,
    /// A weapon with its effective keywords (form keys): the keywords of its record with the
    /// keyword edits of its default mods applied.
    Weapon {
        keywords: &'a [String],
    },
    /// A furniture object with the keywords of its record (form keys).
    Furniture {
        keywords: &'a [String],
    },
    Idle,
    Pipboy,
}

impl<'a> Situation<'a> {
    fn role(self) -> Role {
        match self {
            Self::Unarmed => Role::Mt,
            Self::Weapon { .. } => Role::Weapon,
            Self::Furniture { .. } => Role::Furniture,
            Self::Idle => Role::Idle,
            Self::Pipboy => Role::Pipboy,
        }
    }

    fn target_keywords(self) -> &'a [String] {
        match self {
            Self::Weapon { keywords } | Self::Furniture { keywords } => keywords,
            Self::Unarmed | Self::Idle | Self::Pipboy => &[],
        }
    }
}

/// The subgraphs of one race, and the rule that picks one of them.
///
/// A subgraph applies when the actor has every actor keyword it lists and the target has every
/// target keyword it lists, for the role and perspective asked. Of the applicable subgraphs the
/// one listing the most keywords wins (a subgraph listing none is the default); equally specific
/// ones go to the earlier record entry.
#[derive(Clone, Debug)]
pub struct SubgraphSelector {
    subgraphs: Vec<Subgraph>,
}

impl SubgraphSelector {
    pub fn new(mut subgraphs: Vec<Subgraph>) -> Self {
        subgraphs.sort_by_key(|subgraph| subgraph.ordinal);
        Self { subgraphs }
    }

    /// The subgraphs of `race`, which a race without subgraphs of its own takes from its template
    /// race (followed along the chain).
    pub fn load(db: &DbClient, race: &str) -> Result<Self, SubgraphError> {
        let database = |source| SubgraphError::Database {
            race: race.to_owned(),
            source,
        };
        let mut visited = HashSet::new();
        let mut current = race.to_owned();
        loop {
            if !visited.insert(current.clone()) {
                return Err(SubgraphError::TemplateCycle {
                    race: race.to_owned(),
                    at: current,
                });
            }
            let rows = db.get_race_subgraph_rows(&current).map_err(database)?;
            if !rows.is_empty() {
                let subgraphs = rows
                    .into_iter()
                    .map(Subgraph::try_from)
                    .collect::<Result<_, _>>()
                    .map_err(|source| SubgraphError::Row {
                        race: race.to_owned(),
                        source,
                    })?;
                return Ok(Self::new(subgraphs));
            }
            match db.get_race_template(&current).map_err(database)? {
                Some(template) => current = template,
                None => return Ok(Self::new(Vec::new())),
            }
        }
    }

    /// Every subgraph of the race, in record order.
    #[cfg(test)]
    pub fn subgraphs(&self) -> &[Subgraph] {
        &self.subgraphs
    }

    /// The subgraph for the situation, or `None` when none applies (a race without subgraphs for
    /// that perspective and role). A first-person request never falls back to a third-person
    /// subgraph; the caller decides whether to ask again.
    pub fn select(
        &self,
        perspective: Perspective,
        situation: Situation<'_>,
        actor_keywords: &[String],
    ) -> Option<&Subgraph> {
        let role = situation.role();
        let target = situation.target_keywords();
        let mut best: Option<&Subgraph> = None;
        for subgraph in &self.subgraphs {
            let applies = subgraph.role == role
                && subgraph.perspective == perspective
                && has_all(actor_keywords, &subgraph.actor_keywords)
                && has_all(target, &subgraph.target_keywords);
            if applies && best.is_none_or(|b| subgraph.specificity() > b.specificity()) {
                best = Some(subgraph);
            }
        }
        best
    }
}

fn has_all(have: &[String], required: &[String]) -> bool {
    required.iter().all(|keyword| have.contains(keyword))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::test_support::database_with;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn subgraph(
        ordinal: u32,
        role: Role,
        perspective: Perspective,
        graph: &str,
        actor: &[&str],
        target: &[&str],
    ) -> Subgraph {
        Subgraph {
            ordinal,
            role,
            perspective,
            behavior_graph: graph.to_owned(),
            actor_keywords: keys(actor),
            target_keywords: keys(target),
            anim_paths: Vec::new(),
        }
    }

    fn weapon(ordinal: u32, graph: &str, target: &[&str]) -> Subgraph {
        subgraph(
            ordinal,
            Role::Weapon,
            Perspective::First,
            graph,
            &[],
            target,
        )
    }

    fn picked<'a>(selector: &'a SubgraphSelector, weapon_keywords: &[&str]) -> Option<&'a str> {
        let keywords = keys(weapon_keywords);
        selector
            .select(
                Perspective::First,
                Situation::Weapon {
                    keywords: &keywords,
                },
                &[],
            )
            .map(|s| s.behavior_graph.as_str())
    }

    #[test]
    fn the_subgraph_demanding_most_keywords_wins_even_when_listed_later() {
        let selector = SubgraphSelector::new(vec![
            weapon(0, "default", &[]),
            weapon(1, "general", &["a"]),
            weapon(2, "specific", &["a", "b"]),
        ]);
        assert_eq!(picked(&selector, &["a", "b", "x"]), Some("specific"));
        assert_eq!(picked(&selector, &["a"]), Some("general"));
        assert_eq!(picked(&selector, &["x"]), Some("default"));
    }

    #[test]
    fn a_subgraph_needs_every_keyword_it_lists() {
        let selector = SubgraphSelector::new(vec![weapon(0, "both", &["a", "b"])]);
        assert_eq!(picked(&selector, &["a"]), None);
        assert_eq!(picked(&selector, &["b", "a"]), Some("both"));
    }

    #[test]
    fn equally_specific_subgraphs_go_to_the_earlier_record_entry() {
        let selector = SubgraphSelector::new(vec![
            weapon(5, "later", &["a"]),
            weapon(3, "earlier", &["a"]),
        ]);
        assert_eq!(picked(&selector, &["a"]), Some("earlier"));
    }

    #[test]
    fn role_and_perspective_must_match() {
        let selector = SubgraphSelector::new(vec![
            subgraph(0, Role::Mt, Perspective::First, "mt1", &[], &[]),
            subgraph(1, Role::Mt, Perspective::Third, "mt3", &[], &[]),
            subgraph(2, Role::Pipboy, Perspective::First, "pip", &[], &[]),
        ]);
        let pick = |perspective, situation| {
            selector
                .select(perspective, situation, &[])
                .map(|s| s.behavior_graph.as_str())
        };
        assert_eq!(pick(Perspective::First, Situation::Unarmed), Some("mt1"));
        assert_eq!(pick(Perspective::Third, Situation::Unarmed), Some("mt3"));
        assert_eq!(pick(Perspective::First, Situation::Pipboy), Some("pip"));
        assert_eq!(pick(Perspective::Third, Situation::Pipboy), None);
        assert_eq!(pick(Perspective::First, Situation::Idle), None);
    }

    #[test]
    fn actor_keywords_select_the_variant_that_asks_for_them() {
        let selector = SubgraphSelector::new(vec![
            subgraph(0, Role::Mt, Perspective::First, "plain", &[], &[]),
            subgraph(1, Role::Mt, Perspective::First, "fast", &["fast"], &[]),
        ]);
        let graph = |actor: &[&str]| {
            selector
                .select(Perspective::First, Situation::Unarmed, &keys(actor))
                .map(|s| s.behavior_graph.clone())
        };
        assert_eq!(graph(&[]).as_deref(), Some("plain"));
        assert_eq!(graph(&["fast"]).as_deref(), Some("fast"));
    }

    #[test]
    fn furniture_matches_on_the_furniture_keywords() {
        let selector = SubgraphSelector::new(vec![subgraph(
            0,
            Role::Furniture,
            Perspective::First,
            "chair",
            &[],
            &["chair"],
        )]);
        let chair = keys(&["chair", "other"]);
        let found = selector.select(
            Perspective::First,
            Situation::Furniture { keywords: &chair },
            &[],
        );
        assert_eq!(found.map(|s| s.ordinal), Some(0));
    }

    fn insert_subgraph(race: &str, ordinal: u32, role: &str, graph: &str) -> String {
        format!(
            "INSERT INTO race_subgraphs VALUES ('{race}', {ordinal}, '{role}', 'First', '{graph}', NULL, NULL, '[\"p\"]');"
        )
    }

    #[test]
    fn a_race_without_subgraphs_takes_those_of_its_template_chain() {
        let db = database_with(&format!(
            "INSERT INTO races (form_key, template_race) VALUES ('child', 'mid'), ('mid', 'base'), ('base', NULL);
             {}",
            insert_subgraph("base", 0, "MT", "base.hkx")
        ));
        let selector = SubgraphSelector::load(&db, "child").unwrap();
        let found = selector.select(Perspective::First, Situation::Unarmed, &[]);
        assert_eq!(found.unwrap().behavior_graph, "base.hkx");
        assert_eq!(found.unwrap().anim_paths, keys(&["p"]));
    }

    #[test]
    fn a_race_with_subgraphs_does_not_inherit_its_templates() {
        let db = database_with(&format!(
            "INSERT INTO races (form_key, template_race) VALUES ('own', 'base'), ('base', NULL);
             {} {}",
            insert_subgraph("own", 0, "MT", "own.hkx"),
            insert_subgraph("base", 0, "Pipboy", "base.hkx"),
        ));
        let selector = SubgraphSelector::load(&db, "own").unwrap();
        assert!(
            selector
                .select(Perspective::First, Situation::Pipboy, &[])
                .is_none()
        );
    }

    #[test]
    fn a_race_chain_without_any_subgraphs_selects_nothing() {
        let db = database_with("INSERT INTO races (form_key, template_race) VALUES ('a', NULL);");
        let selector = SubgraphSelector::load(&db, "a").unwrap();
        assert!(
            selector
                .select(Perspective::First, Situation::Unarmed, &[])
                .is_none()
        );
    }

    #[test]
    fn template_cycles_are_reported() {
        let db = database_with(
            "INSERT INTO races (form_key, template_race) VALUES ('a', 'b'), ('b', 'a');",
        );
        assert!(matches!(
            SubgraphSelector::load(&db, "a"),
            Err(SubgraphError::TemplateCycle { at, .. }) if at == "a"
        ));
    }

    #[test]
    fn an_unknown_race_is_reported() {
        let db = database_with("");
        assert!(matches!(
            SubgraphSelector::load(&db, "missing"),
            Err(SubgraphError::Database { .. })
        ));
    }

    #[test]
    fn an_unknown_role_is_reported() {
        let db = database_with(&format!(
            "INSERT INTO races (form_key) VALUES ('a'); {}",
            insert_subgraph("a", 0, "Dance", "x.hkx")
        ));
        assert!(matches!(
            SubgraphSelector::load(&db, "a"),
            Err(SubgraphError::Row {
                source: SubgraphParseError::UnknownRole { .. },
                ..
            })
        ));
    }
}
