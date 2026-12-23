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
use std::collections::HashMap;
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
    /// TrackShape index of a junction (`TrJunctionNode`), if present.
    pub junction_shape: Option<usize>,
    /// Main route of the junction's TrackShape (0 or 1), set from
    /// tsection.dat so a junction keeps its main line like OpenRails.
    pub main_route: usize,
}

/// One full row of a real `.tdb` `TrVectorSections` block.
/// Positions are real world metres (tile * 2048 + local), angles are radians.
#[derive(Debug, Clone, Copy, Default)]
pub struct TdbRow {
    pub section: usize,
    pub shape: usize,
    pub uid: usize,
    /// World file tile X/Z that holds the TrackObj for this row.
    pub tile_x: i32,
    pub tile_z: i32,
    /// Real world metres in f64: tile * 2048 + local. World coordinates are
    /// about 26 million metres, where f32 steps by 2 m, so keep f64 here
    /// until the route origin has been subtracted.
    pub x: f64,
    pub y: f32,
    pub z: f64,
    pub ax: f32,
    pub ay: f32,
    pub az: f32,
}

#[derive(Debug, Clone)]
pub struct GraphEdge {
    pub id: usize,
    pub from: usize,
    /// Next node along the pin, or None for a dead end.
    pub to: Option<usize>,
    /// Section indices from the source node, in order.
    pub sections: Vec<usize>,
    /// Full `.tdb` rows for the edge sections, in travel order (raw rows in
    /// reverse order when the edge is walked backward).
    pub rows: Vec<TdbRow>,
    /// True when the edge walks the node sections in reverse, so each
    /// section curvature must be negated.
    pub reversed: bool,
    /// Pin index inside the source node (`TrPins` order), when from real pins.
    pub pin_index: Option<usize>,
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
    /// The .tdb declared pins (real `TrPin` or sample `Pin` blocks), so the
    /// planned section order is the real line and not loose sections.
    pub linked: bool,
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

    /// Outgoing edges of `node`. When the walk came from `prev`, the edge
    /// back to it is skipped; real .tdb pins link both ways.
    fn outgoing_from(&self, node: usize, prev: Option<usize>) -> Vec<&GraphEdge> {
        let all: Vec<&GraphEdge> = self.edges.iter().filter(|e| e.from == node).collect();
        if let Some(prev) = prev {
            let forward: Vec<&GraphEdge> =
                all.iter().copied().filter(|e| e.to != Some(prev)).collect();
            if forward.len() < all.len() {
                return forward;
            }
        }
        all
    }

    /// Rough size of the network reachable from `edge_id`, counted in edges
    /// plus sections. A flood fill (each edge once) keeps this cheap on real
    /// routes with hundreds of junctions. Used to keep the main line at a
    /// junction when the player has not asked for a branch.
    fn reach_len(&self, edge_id: usize) -> usize {
        let mut seen = vec![edge_id];
        let mut stack = vec![edge_id];
        let mut total = 0usize;
        while let Some(id) = stack.pop() {
            if seen.len() > 4000 {
                break;
            }
            let Some(edge) = self
                .edges
                .get(id)
                .filter(|e| e.id == id)
                .or_else(|| self.edges.iter().find(|e| e.id == id))
            else {
                continue;
            };
            total += edge.sections.len() + 1;
            let Some(next) = edge.to else {
                continue;
            };
            if !self.has_node(next) || self.kind(next) == NodeKind::End {
                continue;
            }
            for out in self.outgoing_from(next, Some(edge.from)) {
                if !seen.contains(&out.id) {
                    seen.push(out.id);
                    stack.push(out.id);
                }
            }
        }
        total
    }

    /// Follow the graph from an end node and list the edge ids in order.
    /// At a junction, a switch name in `branches` takes the branch pin;
    /// otherwise the longer continuation is used, so the main line is kept.
    /// Real routes have many end nodes (siding ends), so every end is tried
    /// and the longest run is the route.
    pub fn plan(&self, branches: &[String]) -> Vec<usize> {
        if self.nodes.is_empty() || self.edges.is_empty() {
            return Vec::new();
        }
        let mut starts: Vec<usize> = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::End)
            .map(|n| n.id)
            .collect();
        if starts.is_empty() {
            starts = self
                .nodes
                .iter()
                .filter(|n| !self.edges.iter().any(|e| e.to == Some(n.id)))
                .map(|n| n.id)
                .collect();
        }
        if starts.is_empty() {
            starts.push(self.nodes[0].id);
        }
        starts.sort_unstable();
        let mut best: Vec<usize> = Vec::new();
        let mut best_sections = 0usize;
        let mut reach_cache: HashMap<usize, usize> = HashMap::new();
        for start in starts {
            let edges = self.walk(start, branches, &mut reach_cache);
            let sections: usize = edges
                .iter()
                .filter_map(|id| self.edges.iter().find(|e| e.id == *id))
                .map(|e| e.sections.len())
                .sum();
            if sections > best_sections || (sections == best_sections && best.is_empty()) {
                best_sections = sections;
                best = edges;
            }
        }
        best
    }

    /// Walk from `start` along the pins and collect the edge ids in order.
    /// Real routes can loop back through a junction (a balloon or wye), so a
    /// revisited junction does not end the run: it leaves by a pin that has
    /// not been used yet. An edge is never used twice.
    fn walk(
        &self,
        start: usize,
        branches: &[String],
        reach_cache: &mut HashMap<usize, usize>,
    ) -> Vec<usize> {
        let mut prev: Option<usize> = None;
        let mut cur = start;
        let mut used: Vec<usize> = Vec::new();
        let mut out = Vec::new();
        let mut arrived_reversed = false;
        loop {
            // An end node is only left when it is where the line starts.
            if prev.is_some() && self.kind(cur) == NodeKind::End {
                break;
            }
            let outgoing_all = self.outgoing_from(cur, prev);
            let all_unused: Vec<&GraphEdge> = outgoing_all
                .iter()
                .copied()
                .filter(|e| !used.contains(&e.id))
                .collect();
            if all_unused.is_empty() {
                break;
            }
            let is_junction = self.kind(cur) == NodeKind::Junction;
            let want_branch = is_junction && branches.iter().any(|b| *b == junction_name(cur));
            let node = self.nodes.iter().find(|n| n.id == cur);
            let main_route = node.map(|n| n.main_route).unwrap_or(0);
            let edge = if is_junction {
                let has_pins = all_unused.iter().any(|e| e.pin_index.is_some());
                if arrived_reversed && !want_branch {
                    // Entering a junction backward (from a branch or main
                    // route output) leaves through its input pin, as
                    // OpenRails Traveller does for a backward traveller.
                    all_unused
                        .iter()
                        .copied()
                        .find(|e| e.pin_index == Some(0))
                        .unwrap_or(all_unused[0])
                } else {
                    let route = if want_branch {
                        if main_route == 0 { 1 } else { 0 }
                    } else {
                        main_route
                    };
                    if has_pins {
                        all_unused
                            .iter()
                            .copied()
                            .find(|e| e.pin_index == Some(1 + route))
                            .or_else(|| all_unused.get(route).copied())
                            .unwrap_or(all_unused[0])
                    } else {
                        let mut outputs = all_unused.clone();
                        if outputs.len() > 1 {
                            if want_branch {
                                outputs.rotate_left(1);
                            } else if route > 0 && main_route != 0 {
                                let shift = route.min(outputs.len() - 1);
                                outputs.rotate_left(shift);
                            }
                        }
                        if outputs.len() > 1 && !want_branch && main_route == 0 {
                            // Legacy graphs without tsection MainRoute data
                            // keep the longest continuation as the main line.
                            let mut best = outputs[0];
                            let mut best_len = *reach_cache
                                .entry(best.id)
                                .or_insert_with(|| self.reach_len(best.id));
                            for candidate in &outputs[1..] {
                                let len = *reach_cache
                                    .entry(candidate.id)
                                    .or_insert_with(|| self.reach_len(candidate.id));
                                if len > best_len {
                                    best_len = len;
                                    best = candidate;
                                }
                            }
                            best
                        } else {
                            outputs[0]
                        }
                    }
                }
            } else {
                all_unused[0]
            };
            used.push(edge.id);
            out.push(edge.id);
            if out.len() > self.edges.len() {
                break;
            }
            arrived_reversed = edge.reversed;
            match edge.to {
                Some(next) if self.has_node(next) => {
                    prev = Some(cur);
                    cur = next;
                }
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
                    out.push(*section);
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
    // Real .tdb files mark end nodes with TrEndNode and use TrPin blocks;
    // the sample layout has neither and is linked in node order instead.
    let mut has_real_pins = false;
    let mut node_sections: HashMap<usize, (Vec<usize>, Vec<TdbRow>)> = HashMap::new();
    let mut real_pin_specs: Vec<(usize, usize, bool, usize)> = Vec::new();
    for block in nested_blocks(&root, "TrackNode") {
        let Some(id) = block.numbers().first().copied() else {
            continue;
        };
        if !id.is_finite() || id < 0.0 {
            continue;
        }
        let id = id as usize;
        let junction_node = block
            .child("TrJunctionNode")
            .cloned()
            .or_else(|| nested_blocks(&block, "TrJunctionNode").into_iter().next());
        let junction = junction_node.is_some();
        let junction_shape = junction_node
            .as_ref()
            .and_then(|n| n.numbers().get(1).copied())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v as usize);
        let mut sections: Vec<usize> = Vec::new();
        let mut rows: Vec<TdbRow> = Vec::new();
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
            // Real .tdb files store the sections of a vector node in one flat
            // block: `TrVectorSections ( count SectionIdx ShapeIdx ... x16 )`.
            // Only the stored row count is used, so the other numbers on each
            // row (tile, position, angles) are not taken for section indices.
            for flat in nested_blocks(&block, "TrVectorSections") {
                let nums = flat.numbers();
                let count = nums.first().copied().unwrap_or(0.0);
                if !(count.is_finite() && count > 0.0 && count <= 5000.0) {
                    continue;
                }
                let count = count as usize;
                if nums.len() < 1 + count * 16 {
                    continue;
                }
                for row in 0..count {
                    let start = 1 + row * 16;
                    let index = nums[start];
                    if index.is_finite() && index >= 0.0 {
                        sections.push(index as usize);
                        let row = &nums[start..start + 16];
                        rows.push(TdbRow {
                            section: row[0] as usize,
                            shape: row[1] as usize,
                            uid: row[4] as usize,
                            // World file reference tile, not the tile base
                            // used for the world coordinates: a row can sit
                            // near a tile edge with a wrapped local offset.
                            tile_x: row[2] as i32,
                            tile_z: row[3] as i32,
                            x: row[8] as f64 * 2048.0 + row[10] as f64,
                            y: row[11],
                            z: row[9] as f64 * 2048.0 + row[12] as f64,
                            ax: row[13],
                            ay: row[14],
                            az: row[15],
                        });
                    }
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
        // Real .tdb pins: `TrPin ( link direction )`. Direction 1 means the
        // pin is at the far (forward) end of this node's sections, so leaving
        // through it walks the sections forward. Direction 0 means the near
        // end, so leaving through it walks the sections in reverse.
        let mut real_pins: Vec<(usize, bool)> = Vec::new();
        for pin in nested_blocks(&block, "TrPin") {
            let nums = pin.numbers();
            let link = nums.first().copied();
            if let Some(link) = link {
                if link.is_finite() && link >= 0.0 {
                    let forward = nums.get(1).copied().unwrap_or(1.0) >= 0.5;
                    real_pins.push((link as usize, forward));
                }
            }
        }
        let is_end =
            block.child("TrEndNode").is_some() || !nested_blocks(&block, "TrEndNode").is_empty();
        if !graph.nodes.iter().any(|n| n.id == id) {
            let kind = if junction {
                NodeKind::Junction
            } else if is_end {
                NodeKind::End
            } else {
                NodeKind::Plain
            };
            graph.nodes.push(GraphNode {
                id,
                kind,
                junction_shape,
                main_route: 0,
            });
        }
        if junction {
            graph.switches.push(GraphSwitch {
                name: junction_name(id),
                node: id,
                options: vec!["Normal".to_string(), "Branch".to_string()],
            });
        }
        if !real_pins.is_empty() {
            has_real_pins = true;
            // Real `.tdb` pins belong to the destination node's traversal:
            // `TrPin ( link direction )` enters `link` at the forward end
            // when direction is 1 and at the far end when it is 0. Remember
            // this node's sections, then build the edges after every node is
            // known so each edge carries the destination node's rows.
            node_sections.insert(id, (sections.clone(), rows.clone()));
            for (pin_pos, (target, forward)) in real_pins.iter().enumerate() {
                real_pin_specs.push((id, *target, *forward, pin_pos));
            }
        } else if pins.is_empty() {
            // No pin data: one edge to a virtual next node with no sections.
            let edge_id = graph.edges.len();
            graph.edges.push(GraphEdge {
                id: edge_id,
                from: id,
                to: None,
                sections,
                rows,
                reversed: false,
                pin_index: None,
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
                    rows: if pin_index == 0 {
                        rows.clone()
                    } else {
                        Vec::new()
                    },
                    reversed: false,
                    pin_index: None,
                });
            }
        }
    }
    // Build real-pin edges with the destination node's section rows in
    // travel order. A junction and an end node have no sections of their own.
    for (from, target, pin_forward, pin_pos) in real_pin_specs {
        let edge_id = graph.edges.len();
        // A junction pin points at a route leaving the switch. Its vector
        // node always starts in forward order there; the pin direction is
        // only a TDB marker for switch routing in some route files.
        // The pin direction tells how the destination node is walked:
        // 1 = forward from its first row, 0 = backward from its last row.
        let forward = pin_forward;
        let (edge_sections, edge_rows) = if let Some((sections, rows)) = node_sections.get(&target)
        {
            if forward {
                (sections.clone(), rows.clone())
            } else {
                let mut rev = sections.clone();
                rev.reverse();
                let mut rrev = rows.clone();
                rrev.reverse();
                (rev, rrev)
            }
        } else {
            (Vec::new(), Vec::new())
        };
        graph.edges.push(GraphEdge {
            id: edge_id,
            from,
            to: Some(target),
            sections: edge_sections,
            rows: edge_rows,
            reversed: !forward,
            pin_index: Some(pin_pos),
        });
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
    // Sample-style graphs without real pins: nodes with no incoming edge are
    // ends unless they are junctions. Real .tdb files mark their own ends.
    if !has_real_pins {
        for node in &mut graph.nodes {
            let incoming = graph.edges.iter().any(|e| e.to == Some(node.id));
            if node.kind == NodeKind::Plain && !incoming {
                node.kind = NodeKind::End;
            }
        }
    }
    graph.linked = has_pins || has_real_pins;
    graph
}

/// Result of planning an OpenRails route from its `.tdb`.
#[derive(Debug, Clone, Default)]
pub struct TdbPlan {
    pub sections: Vec<usize>,
    /// Parallel to `sections`: true when that section is walked backward.
    pub reversals: Vec<bool>,
    /// Parallel to `sections`: full `.tdb` row data in travel order.
    pub rows: Vec<TdbRow>,
    pub switches: Vec<SwitchInfo>,
    pub junctions: usize,
    /// The .tdb linked its nodes (pins or end nodes), so the plan is the
    /// real track order and not a list of loose sections.
    pub linked: bool,
    /// Real world X/Z of the first two planned section starts. Used to line
    /// up OpenRails scenery with the baked track.
    pub anchor: Option<([f32; 2], [f32; 2])>,
}

/// Plan the section order for a `.tdb` file and the switches it contains.
pub fn tdb_plan(path: &Path, branches: &[String]) -> Result<TdbPlan, String> {
    tdb_plan_with_main_routes(path, branches, &HashMap::new())
}

/// Like `tdb_plan`, with the junction `MainRoute` values read from
/// tsection.dat. OpenRails sets the default switch route to the TrackShape
/// MainRoute, so this keeps the planned line on the drawn main route.
pub fn tdb_plan_with_main_routes(
    path: &Path,
    branches: &[String],
    main_routes: &HashMap<usize, usize>,
) -> Result<TdbPlan, String> {
    let text = read_text(path)?;
    let mut graph = parse_tdb(&text);
    for node in &mut graph.nodes {
        if let Some(shape) = node.junction_shape {
            if let Some(route) = main_routes.get(&shape) {
                node.main_route = *route;
            }
        }
    }
    let edge_ids = graph.plan(branches);
    let mut planned: Vec<usize> = Vec::new();
    let mut reversals: Vec<bool> = Vec::new();
    let mut rows: Vec<TdbRow> = Vec::new();
    let mut points: Vec<[f32; 2]> = Vec::new();
    for edge_id in &edge_ids {
        if let Some(edge) = graph.edges.iter().find(|e| e.id == *edge_id) {
            let rows_match = edge.rows.len() == edge.sections.len();
            for (index, section) in edge.sections.iter().enumerate() {
                planned.push(*section);
                reversals.push(edge.reversed);
                if rows_match {
                    let row = edge.rows[index];
                    rows.push(row);
                    if points.len() < 2 {
                        points.push([row.x as f32, row.z as f32]);
                    }
                }
            }
        }
    }
    let anchor = if points.len() == 2 {
        Some((points[0], points[1]))
    } else {
        None
    };
    let switches = graph
        .switches
        .iter()
        .map(|s| SwitchInfo {
            name: s.name.clone(),
            options: s.options.clone(),
        })
        .collect();
    Ok(TdbPlan {
        sections: planned,
        switches,
        junctions: graph.switches.len(),
        linked: graph.linked,
        anchor,
        rows,
        reversals,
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
            junction_shape: None,
            main_route: 0,
        });
        graph.nodes.push(GraphNode {
            id: 1,
            kind: NodeKind::End,
            junction_shape: None,
            main_route: 0,
        });
        graph.edges.push(GraphEdge {
            id: 0,
            from: 0,
            to: Some(1),
            sections: Vec::new(),
            rows: Vec::new(),
            reversed: false,
            pin_index: None,
        });
        return graph;
    }
    graph.nodes.push(GraphNode {
        id: 0,
        kind: NodeKind::Junction,
        junction_shape: None,
        main_route: 0,
    });
    graph.nodes.push(GraphNode {
        id: 1,
        kind: NodeKind::End,
        junction_shape: None,
        main_route: 0,
    });
    graph.edges.push(GraphEdge {
        id: 0,
        from: 0,
        to: Some(1),
        sections: Vec::new(),
        rows: Vec::new(),
        reversed: false,
        pin_index: None,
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
            rows: Vec::new(),
            reversed: false,
            pin_index: None,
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

    fn row(section: usize) -> String {
        // One TrVectorSections row: SectionIndex ShapeIndex WFNameX WFNameZ
        // WorldFileUiD Flag1 Flag2 "00" TileX TileZ X Y Z AX AY AZ
        format!(
            "{section} 218 -12858 14731 1918 0 1 00 -12858 14731 614.2 274.2 841.5 0.0 0.0 0.0 "
        )
    }

    #[test]
    fn reads_real_flat_vector_sections_and_tr_pins() {
        let text = format!(
            "SIMISA@@@@@@@@@@JINX0T1t______\n\
TrackDB (\n\
  TrackNodes ( 6\n\
    TrackNode ( 1 TrEndNode ( 0 ) TrPins ( 1 0 TrPin ( 2 1 ) ) )\n\
    TrackNode ( 2 TrVectorNode ( TrVectorSections ( 2 {} {} ) ) TrPins ( 1 1 TrPin ( 1 0 ) TrPin ( 3 1 ) ) )\n\
    TrackNode ( 3 TrJunctionNode ( 0 0 0 ) TrPins ( 1 2 TrPin ( 2 1 ) TrPin ( 4 1 ) TrPin ( 5 1 ) ) )\n\
    TrackNode ( 4 TrVectorNode ( TrVectorSections ( 2 {} {} ) ) TrPins ( 1 1 TrPin ( 3 0 ) TrPin ( 6 1 ) ) )\n\
    TrackNode ( 5 TrVectorNode ( TrVectorSections ( 1 {} ) ) TrPins ( 1 1 TrPin ( 3 0 ) TrPin ( 6 1 ) ) )\n\
    TrackNode ( 6 TrEndNode ( 0 ) TrPins ( 1 0 TrPin ( 4 0 ) ) )\n\
  )\n\
)\n",
            row(10),
            row(11),
            row(12),
            row(13),
            row(14)
        );
        let graph = parse_tdb(&text);
        assert_eq!(graph.switches.len(), 1);
        // Start at the end node, cross the junction on the longer route.
        let normal = graph.planned_sections(&[]);
        assert_eq!(normal, vec![10, 11, 12, 13]);
        let branch = graph.planned_sections(&["Junction 3".to_string()]);
        assert_eq!(branch, vec![10, 11, 14]);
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
