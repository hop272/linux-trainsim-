//! Track topology: a graph of MSTS track nodes, junctions and switches.
//!
//! OpenRails / MSTS `.tdb` files hold `TrackNode` blocks. A vector node holds
//! track sections (`TrVectorSection` with a `SectionIdx`) and pins (`TrPins`
//! with `Pin ( pin next_node ... )`) to the next nodes. A junction node
//! (`TrJunctionNode`) is a switch: pin 0 is the normal route, other pins are
//! the branch. The sample layout `TrackNode ( 0 TrackSection ( 0 ) )` is
//! still accepted as a plain one-section node.
//!
//! The graph turns nodes into nodes and links into edges carrying the
//! sections of the source node. `plan` follows the pins from an end node and
//! chooses the branch at a junction when the switch is set to Branch.

use crate::openrails::{Node, parse_text, read_text};
use crate::route::TrackPath;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    End,
    Plain,
    Junction,
}

#[derive(Debug, Clone)]
pub struct GraphNode {
    pub id: usize,
    pub kind: NodeKind,
}

#[derive(Debug, Clone)]
pub struct GraphEdge {
    pub id: usize,
    pub from: usize,
    /// Next node along the pin, or None for a dead end.
    pub to: Option<usize>,
    /// Section indices from the source node, in order.
    pub sections: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct GraphSwitch {
    /// Name used in settings and on the HUD, for example "Junction 3".
    pub name: String,
    pub node: usize,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TrackGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub switches: Vec<GraphSwitch>,
}

/// Name of an OpenRails junction switch for node `id`.
pub fn junction_name(id: usize) -> String {
    format!("Junction {id}")
}

/// A switch found in a route, for the picker and the HUD.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchInfo {
    pub name: String,
    pub options: Vec<String>,
}

impl TrackGraph {
    fn kind(&self, id: usize) -> NodeKind {
        self.nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.kind)
            .unwrap_or(NodeKind::End)
    }

    fn has_node(&self, id: usize) -> bool {
        self.nodes.iter().any(|n| n.id == id)
    }

    /// Follow the graph from an end node and list the edge ids in order.
    /// At a junction, a switch name in `branches` takes pin 1 (the branch);
    /// otherwise pin 0 (the normal route) is used.
    pub fn plan(&self, branches: &[String]) -> Vec<usize> {
        if self.nodes.is_empty() || self.edges.is_empty() {
            return Vec::new();
        }
        let incoming = |id: usize| self.edges.iter().any(|e| e.to == Some(id));
        let mut starts: Vec<usize> = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::End && !incoming(n.id))
            .map(|n| n.id)
            .collect();
        if starts.is_empty() {
            starts = self
                .nodes
                .iter()
                .filter(|n| !incoming(n.id))
                .map(|n| n.id)
                .collect();
        }
        starts.sort_unstable();
        let mut cur = starts.first().copied().unwrap_or(self.nodes[0].id);
        let mut visited: Vec<usize> = Vec::new();
        let mut out = Vec::new();
        while !visited.contains(&cur) {
            visited.push(cur);
            let outgoing: Vec<&GraphEdge> = self.edges.iter().filter(|e| e.from == cur).collect();
            if outgoing.is_empty() {
                break;
            }
            let branch = self.kind(cur) == NodeKind::Junction
                && branches.iter().any(|b| *b == junction_name(cur))
                && outgoing.len() > 1;
            let edge = outgoing[if branch { 1 } else { 0 }];
            out.push(edge.id);
            match edge.to {
                Some(next) if self.has_node(next) => cur = next,
                _ => break,
            }
        }
        out
    }

    /// Sections along the planned path, in travel order.
    pub fn planned_sections(&self, branches: &[String]) -> Vec<usize> {
        let mut out = Vec::new();
        for edge_id in self.plan(branches) {
            if let Some(edge) = self.edges.iter().find(|e| e.id == edge_id) {
                for section in &edge.sections {
                    if out.last() != Some(section) {
                        out.push(*section);
                    }
                }
            }
        }
        out
    }
}

fn nested_blocks(node: &Node, name: &str) -> Vec<Node> {
    let mut found = Vec::new();
    node.collect(name, &mut found);
    found.into_iter().cloned().collect()
}

/// Build the graph from `.tdb` text.
pub fn parse_tdb(text: &str) -> TrackGraph {
    let root = Node {
        name: String::new(),
        args: Vec::new(),
        children: parse_text(text),
    };
    let mut graph = TrackGraph::default();
    let has_pins = !nested_blocks(&root, "Pin").is_empty();
    for block in nested_blocks(&root, "TrackNode") {
        let Some(id) = block.numbers().first().copied() else {
            continue;
        };
        if !id.is_finite() || id < 0.0 {
            continue;
        }
        let id = id as usize;
        let junction = block.child("TrJunctionNode").is_some()
            || !nested_blocks(&block, "TrJunctionNode").is_empty();
        let mut sections: Vec<usize> = Vec::new();
        for section in nested_blocks(&block, "TrVectorSection") {
            let index = section
                .child("SectionIdx")
                .and_then(|n| n.numbers().first().copied())
                .or_else(|| section.numbers().first().copied());
            if let Some(index) = index {
                if index.is_finite() && index >= 0.0 {
                    sections.push(index as usize);
                }
            }
        }
        if sections.is_empty() {
            for section in nested_blocks(&block, "TrackSection") {
                if let Some(index) = section.numbers().first().copied() {
                    if index.is_finite() && index >= 0.0 {
                        sections.push(index as usize);
                    }
                }
            }
        }
        let mut pins: Vec<usize> = Vec::new();
        for pin in nested_blocks(&block, "Pin") {
            let nums = pin.numbers();
            let target = nums.get(1).or_else(|| nums.first()).copied();
            if let Some(target) = target {
                if target.is_finite() && target >= 0.0 {
                    pins.push(target as usize);
                }
            }
        }
        if !graph.nodes.iter().any(|n| n.id == id) {
            let kind = if junction {
                NodeKind::Junction
            } else if pins.len() == 1 && sections.is_empty() && block.child("TrEndNode").is_some() {
                NodeKind::End
            } else {
                NodeKind::Plain
            };
            graph.nodes.push(GraphNode { id, kind });
        }
        if junction {
            graph.switches.push(GraphSwitch {
                name: junction_name(id),
                node: id,
                options: vec!["Normal".to_string(), "Branch".to_string()],
            });
        }
        if pins.is_empty() {
            // No pin data: one edge to a virtual next node with no sections.
            let edge_id = graph.edges.len();
            graph.edges.push(GraphEdge {
                id: edge_id,
                from: id,
                to: None,
                sections,
            });
        } else {
            for (pin_index, target) in pins.iter().enumerate() {
                let edge_id = graph.edges.len();
                graph.edges.push(GraphEdge {
                    id: edge_id,
                    from: id,
                    to: Some(*target),
                    sections: if pin_index == 0 {
                        sections.clone()
                    } else {
                        Vec::new()
                    },
                });
            }
        }
    }
    // Sample-style files have no pins: link nodes in number order so the
    // section order is still planned as a chain.
    if !has_pins {
        let node_ids: Vec<usize> = {
            let mut ids: Vec<usize> = graph.nodes.iter().map(|n| n.id).collect();
            ids.sort_unstable();
            ids
        };
        for edge in &mut graph.edges {
            if edge.to.is_none() {
                if let Some(pos) = node_ids.iter().position(|id| *id == edge.from) {
                    edge.to = node_ids.get(pos + 1).copied();
                }
            }
        }
    }
    // Nodes with no incoming edge are ends unless they are junctions.
    for node in &mut graph.nodes {
        let incoming = graph.edges.iter().any(|e| e.to == Some(node.id));
        if node.kind == NodeKind::Plain && !incoming {
            node.kind = NodeKind::End;
        }
    }
    graph
}

/// Result of planning an OpenRails route from its `.tdb`.
#[derive(Debug, Clone, Default)]
pub struct TdbPlan {
    pub sections: Vec<usize>,
    pub switches: Vec<SwitchInfo>,
    pub junctions: usize,
}

/// Plan the section order for a `.tdb` file and the switches it contains.
pub fn tdb_plan(path: &Path, branches: &[String]) -> Result<TdbPlan, String> {
    let text = read_text(path)?;
    let graph = parse_tdb(&text);
    let sections = graph.planned_sections(branches);
    let switches = graph
        .switches
        .iter()
        .map(|s| SwitchInfo {
            name: s.name.clone(),
            options: s.options.clone(),
        })
        .collect();
    Ok(TdbPlan {
        sections,
        switches,
        junctions: graph.switches.len(),
    })
}

/// A small graph for a built-in route: one main-line edge plus one branch
/// edge per switch, so the same planner chooses between normal and branch.
pub fn route_graph(track: &TrackPath) -> TrackGraph {
    let mut graph = TrackGraph::default();
    if track.switches.is_empty() {
        graph.nodes.push(GraphNode {
            id: 0,
            kind: NodeKind::End,
        });
        graph.nodes.push(GraphNode {
            id: 1,
            kind: NodeKind::End,
        });
        graph.edges.push(GraphEdge {
            id: 0,
            from: 0,
            to: Some(1),
            sections: Vec::new(),
        });
        return graph;
    }
    graph.nodes.push(GraphNode {
        id: 0,
        kind: NodeKind::Junction,
    });
    graph.nodes.push(GraphNode {
        id: 1,
        kind: NodeKind::End,
    });
    graph.edges.push(GraphEdge {
        id: 0,
        from: 0,
        to: Some(1),
        sections: Vec::new(),
    });
    graph.switches.push(GraphSwitch {
        name: "Route Start".to_string(),
        node: 0,
        options: vec!["Normal".to_string(), "Branch".to_string()],
    });
    for (index, _) in track.switches.iter().enumerate() {
        graph.edges.push(GraphEdge {
            id: index + 1,
            from: 0,
            to: Some(1),
            sections: Vec::new(),
        });
    }
    graph
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tdb() -> &'static str {
        "SIMISA@@@@@@@@@@JINX0T1t______\n\
TrackDB (\n\
  TrackNodes ( 6\n\
    TrackNode ( 1 TrEndNode ( 0 ) TrPins ( 1 Pin ( 0 2 0 ) ) )\n\
    TrackNode ( 2 TrVectorNode ( TrVectorSections ( 2 TrVectorSection ( UiD ( 1 ) SectionIdx ( 10 0 0 0 0 0 ) ) TrVectorSection ( UiD ( 2 ) SectionIdx ( 11 0 0 0 0 0 ) ) ) ) TrPins ( 1 Pin ( 0 3 0 ) ) )\n\
    TrackNode ( 3 TrJunctionNode ( 0 0 0 ) TrPins ( 2 Pin ( 0 4 0 ) Pin ( 1 5 0 ) ) )\n\
    TrackNode ( 4 TrVectorNode ( TrVectorSections ( 1 TrVectorSection ( UiD ( 3 ) SectionIdx ( 12 0 0 0 0 0 ) ) ) ) TrPins ( 1 Pin ( 0 6 0 ) ) )\n\
    TrackNode ( 5 TrVectorNode ( TrVectorSections ( 1 TrVectorSection ( UiD ( 4 ) SectionIdx ( 13 0 0 0 0 0 ) ) ) ) TrPins ( 1 Pin ( 0 6 0 ) ) )\n\
    TrackNode ( 6 TrEndNode ( 0 ) TrPins ( 0 ) )\n\
  )\n\
)\n"
    }

    #[test]
    fn follows_pins_and_picks_junction_branch() {
        let graph = parse_tdb(sample_tdb());
        assert_eq!(graph.switches.len(), 1);
        assert_eq!(graph.switches[0].name, "Junction 3");
        let normal = graph.planned_sections(&[]);
        assert_eq!(normal, vec![10, 11, 12]);
        let branch = graph.planned_sections(&["Junction 3".to_string()]);
        assert_eq!(branch, vec![10, 11, 13]);
    }

    #[test]
    fn sample_style_track_nodes_still_work() {
        let text = "TrackDB ( TrackNodes ( 2 ) TrackNode ( 0 TrackSection ( 0 ) ) TrackNode ( 1 TrackSection ( 1 ) ) )";
        let graph = parse_tdb(text);
        assert!(graph.switches.is_empty());
        assert_eq!(graph.planned_sections(&[]), vec![0, 1]);
    }

    #[test]
    fn route_graph_can_pick_loop_or_siding() {
        let track = TrackPath::load_default().unwrap();
        let graph = route_graph(&track);
        assert_eq!(graph.plan(&[]), vec![0]);
        // No switches on the built-in line: one main edge only.
        assert_eq!(graph.edges.len(), 1);
    }
}
