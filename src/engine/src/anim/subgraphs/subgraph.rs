use crate::assets::db::race_subgraphs::RaceSubgraphRow;

/// What a subgraph animates (the first `SRAF` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Movement: the actor without a weapon in hand.
    Mt,
    Weapon,
    Furniture,
    Idle,
    Pipboy,
}

/// Which camera a subgraph is for (the second `SRAF` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Perspective {
    First,
    Third,
}

#[derive(Debug, thiserror::Error)]
pub enum SubgraphParseError {
    #[error("subgraph #{ordinal}: unknown role '{role}'")]
    UnknownRole { ordinal: u32, role: String },
    #[error("subgraph #{ordinal}: unknown perspective '{perspective}'")]
    UnknownPerspective { ordinal: u32, perspective: String },
}

/// One entry of a race's subgraph data. Keywords are form keys; paths and the graph name are
/// kept as authored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subgraph {
    /// Position in the record; ties between equally specific subgraphs go to the lower one.
    pub ordinal: u32,
    pub role: Role,
    pub perspective: Perspective,
    pub behavior_graph: String,
    pub actor_keywords: Vec<String>,
    pub target_keywords: Vec<String>,
    /// Folders searched for the graph's clips, first match wins.
    pub anim_paths: Vec<String>,
}

impl Subgraph {
    /// How many keywords the subgraph demands; the more it demands, the more specific it is.
    pub(super) fn specificity(&self) -> usize {
        self.actor_keywords.len() + self.target_keywords.len()
    }
}

impl TryFrom<RaceSubgraphRow> for Subgraph {
    type Error = SubgraphParseError;

    fn try_from(row: RaceSubgraphRow) -> Result<Self, Self::Error> {
        let role = match row.role.as_str() {
            "MT" => Role::Mt,
            "Weapon" => Role::Weapon,
            "Furniture" => Role::Furniture,
            "Idle" => Role::Idle,
            "Pipboy" => Role::Pipboy,
            _ => {
                return Err(SubgraphParseError::UnknownRole {
                    ordinal: row.ordinal,
                    role: row.role,
                });
            }
        };
        let perspective = match row.perspective.as_str() {
            "First" => Perspective::First,
            "Third" => Perspective::Third,
            _ => {
                return Err(SubgraphParseError::UnknownPerspective {
                    ordinal: row.ordinal,
                    perspective: row.perspective,
                });
            }
        };
        Ok(Self {
            ordinal: row.ordinal,
            role,
            perspective,
            behavior_graph: row.behavior_graph,
            actor_keywords: row.actor_keywords,
            target_keywords: row.target_keywords,
            anim_paths: row.anim_paths,
        })
    }
}
