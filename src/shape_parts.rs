//! OpenRails shape part classification (Job 3).
//!
//! OpenRails names the matrix blocks of a vehicle shape after the part they
//! move: `BOGIE`, `BOGIE1`..`BOGIE4` for bogie frames and `WHEELS` /
//! `WHEELS11`..`WHEELS43` for wheelsets (first digit = bogie, second digit =
//! axle). Child matrices inherit the part of their nearest named ancestor.
//! Shapes without these names are kept whole on the fitted body frame.

/// Which lower part a shape matrix belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapePartBinding {
    /// Body: follows the fitted body frame (pitch/roll/tilt).
    Body,
    /// Bogie frame: follows a bogie fit.
    Bogie(usize),
    /// Wheelset: follows one axle rail point.
    Wheel { bogie: usize, axle: usize },
}

/// Matrices are zero-based from OpenRails files but named from one.
pub fn classify_matrix_name(name: &str) -> Option<ShapePartBinding> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    let tail = |prefix: &str| -> Option<&str> { upper.strip_prefix(prefix) };
    if let Some(rest) = tail("BOGIE") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        // OpenRails only treats `BOGIE` and `BOGIE1`..`BOGIE9` as bogie
        // roots. A name such as `BOGIE11` is a child of `BOGIE1`.
        if rest.len() == digits.len() && digits.len() <= 1 {
            let index = if digits.is_empty() {
                0
            } else {
                digits.parse::<usize>().ok()?.saturating_sub(1)
            };
            return Some(ShapePartBinding::Bogie(index));
        }
        return None;
    }
    if let Some(rest) = tail("WHEELS").or_else(|| tail("WHEEL")) {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if rest.len() == digits.len() {
            if digits.is_empty() {
                return Some(ShapePartBinding::Wheel { bogie: 0, axle: 0 });
            }
            if digits.len() == 1 {
                // WHEELS1..9: bogie number, first axle (or wheelset number).
                let bogie = digits.parse::<usize>().ok()?.saturating_sub(1);
                return Some(ShapePartBinding::Wheel { bogie, axle: 0 });
            }
            let mut chars = digits.chars();
            let bogie = chars.next()?.to_digit(10)? as usize;
            let axle = chars.next()?.to_digit(10)? as usize;
            let bogie = bogie.saturating_sub(1);
            let axle = axle.saturating_sub(1);
            return Some(ShapePartBinding::Wheel { bogie, axle });
        }
    }
    if upper.starts_with("BODY") {
        return Some(ShapePartBinding::Body);
    }
    // Any other named matrix is body geometry.
    None
}

/// Resolve a matrix's binding using the hierarchy of parent indices. A child
/// of a named part inherits that part until it has its own name.
pub fn resolve_bindings(names: &[Option<String>], parents: &[i32]) -> Vec<ShapePartBinding> {
    let mut out = vec![ShapePartBinding::Body; names.len()];
    fn resolve_one(
        i: usize,
        names: &[Option<String>],
        parents: &[i32],
        out: &mut Vec<ShapePartBinding>,
        seen: &mut Vec<bool>,
        stack: &mut Vec<usize>,
    ) -> ShapePartBinding {
        if !stack.contains(&i) && names.get(i).and_then(|n| n.as_deref()) == None {
            if let Some(parent) = parents.get(i).copied() {
                if parent >= 0 && (parent as usize) < names.len() && parent as usize != i {
                    let parent_binding =
                        resolve_one(parent as usize, names, parents, out, seen, stack);
                    if parent_binding != ShapePartBinding::Body {
                        return parent_binding;
                    }
                }
            }
        }
        let _ = seen;
        if let Some(name) = names.get(i).and_then(|n| n.as_deref()) {
            if let Some(b) = classify_matrix_name(name) {
                return b;
            }
        }
        // A child of a named part inherits it, even when its own matrix has
        // an unrelated name (for example a wheel sub-matrix).
        if let Some(parent) = parents.get(i).copied() {
            if parent >= 0 && (parent as usize) < names.len() && parent as usize != i {
                stack.push(i);
                let pb = resolve_one(parent as usize, names, parents, out, seen, stack);
                stack.pop();
                if pb != ShapePartBinding::Body && names.get(i).and_then(|n| n.as_deref()).is_none()
                {
                    return pb;
                }
            }
        }
        ShapePartBinding::Body
    }
    for i in 0..names.len() {
        let mut seen = vec![false; names.len()];
        let mut stack = Vec::new();
        out[i] = resolve_one(i, names, parents, &mut out, &mut seen, &mut stack);
    }
    out
}

/// True for a matrix name that OpenRails adds as a bogie part in
/// `MSTSWagonViewer.MatchMatrixToPart`: `BOGIE` or `BOGIE1`..`BOGIE9`.
pub fn is_bogie_root_name(name: &str) -> bool {
    let upper = name.trim().to_ascii_uppercase();
    if upper == "BOGIE" {
        return true;
    }
    let Some(rest) = upper.strip_prefix("BOGIE") else {
        return false;
    };
    rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit()
}

/// For every matrix, find the nearest matrix in its hierarchy chain that is
/// a bogie root. Geometry of that matrix and its children moves with the
/// bogie frame, as OpenRails does when it animates the bogie matrix.
pub fn animated_bogie_roots(names: &[Option<String>], parents: &[i32]) -> Vec<Option<usize>> {
    let mut out = vec![None; names.len()];
    for i in 0..names.len() {
        let mut at = i as i32;
        let mut guard = 0;
        while at >= 0 && (at as usize) < names.len() && guard < names.len() + 1 {
            let idx = at as usize;
            if let Some(name) = names.get(idx).and_then(|n| n.as_deref()) {
                if is_bogie_root_name(name) {
                    out[i] = Some(idx);
                    break;
                }
            }
            let next = parents.get(idx).copied().unwrap_or(-1);
            if next == at {
                break;
            }
            at = next;
            guard += 1;
        }
    }
    out
}

/// Split a flat list of triangle vertex indices into body / bogie / wheel
/// groups for rendering. `triangle_binding` has one entry per triangle.
pub fn group_triangles(
    indices: &[u32],
    triangle_binding: &[ShapePartBinding],
) -> (
    Vec<u32>,
    Vec<(usize, Vec<u32>)>,
    Vec<(usize, usize, Vec<u32>)>,
) {
    let mut body = Vec::new();
    let mut bogies: Vec<(usize, Vec<u32>)> = Vec::new();
    let mut wheels: Vec<(usize, usize, Vec<u32>)> = Vec::new();
    for (t, tri) in indices.chunks_exact(3).enumerate() {
        let binding = triangle_binding
            .get(t)
            .copied()
            .unwrap_or(ShapePartBinding::Body);
        match binding {
            ShapePartBinding::Body => body.extend_from_slice(tri),
            ShapePartBinding::Bogie(b) => {
                if let Some((_, list)) = bogies.iter_mut().find(|(idx, _)| *idx == b) {
                    list.extend_from_slice(tri);
                } else {
                    bogies.push((b, tri.to_vec()));
                }
            }
            ShapePartBinding::Wheel { bogie, axle } => {
                if let Some((_, _, list)) = wheels
                    .iter_mut()
                    .find(|(b, a, _)| *b == bogie && *a == axle)
                {
                    list.extend_from_slice(tri);
                } else {
                    wheels.push((bogie, axle, tri.to_vec()));
                }
            }
        }
    }
    bogies.sort_by_key(|(b, _)| *b);
    wheels.sort_by_key(|(b, a, _)| (*b, *a));
    (body, bogies, wheels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_openrails_matrix_names() {
        assert_eq!(
            classify_matrix_name("BOGIE"),
            Some(ShapePartBinding::Bogie(0))
        );
        assert_eq!(
            classify_matrix_name("BOGIE1"),
            Some(ShapePartBinding::Bogie(0))
        );
        assert_eq!(
            classify_matrix_name("bogie4"),
            Some(ShapePartBinding::Bogie(3))
        );
        assert_eq!(
            classify_matrix_name("WHEELS11"),
            Some(ShapePartBinding::Wheel { bogie: 0, axle: 0 })
        );
        assert_eq!(
            classify_matrix_name("WHEELS12"),
            Some(ShapePartBinding::Wheel { bogie: 0, axle: 1 })
        );
        assert_eq!(
            classify_matrix_name("WHEELS21"),
            Some(ShapePartBinding::Wheel { bogie: 1, axle: 0 })
        );
        assert_eq!(
            classify_matrix_name("WHEELS43"),
            Some(ShapePartBinding::Wheel { bogie: 3, axle: 2 })
        );
        assert_eq!(classify_matrix_name("BODY"), Some(ShapePartBinding::Body));
        assert_eq!(classify_matrix_name("BOGIE11"), None);
        assert_eq!(classify_matrix_name(""), None);
        assert_eq!(classify_matrix_name("random_part"), None);
    }

    #[test]
    fn bogie_roots_bind_bogies_and_their_children() {
        let names = vec![
            Some("BODY".to_string()),
            Some("BOGIE1".to_string()),
            Some("BOGIE11".to_string()),
            Some("WHEELS11".to_string()),
            Some("BOGIE2".to_string()),
            None,
            Some("WHEELS22".to_string()),
            Some("WHEELS12".to_string()),
        ];
        let parents = vec![-1, -1, 1, 2, -1, 4, 5, -1];
        let roots = animated_bogie_roots(&names, &parents);
        assert_eq!(roots[0], None);
        assert_eq!(roots[1], Some(1));
        assert_eq!(roots[2], Some(1));
        assert_eq!(roots[3], Some(1));
        assert_eq!(roots[4], Some(4));
        assert_eq!(roots[5], Some(4));
        assert_eq!(roots[6], Some(4));
        // A wheelset matrix that is not under a bogie stays on the body.
        assert_eq!(roots[7], None);
    }

    #[test]
    fn children_inherit_bogie_and_wheelset_parts() {
        let names = vec![
            Some("BODY".to_string()),
            Some("BOGIE1".to_string()),
            None,
            Some("BOGIE2".to_string()),
            Some("WHEELS21".to_string()),
            None,
        ];
        let parents = vec![-1, -1, 1, -1, 3, 4];
        let got = resolve_bindings(&names, &parents);
        assert_eq!(got[0], ShapePartBinding::Body);
        assert_eq!(got[1], ShapePartBinding::Bogie(0));
        assert_eq!(got[2], ShapePartBinding::Bogie(0));
        assert_eq!(got[3], ShapePartBinding::Bogie(1));
        assert_eq!(got[4], ShapePartBinding::Wheel { bogie: 1, axle: 0 });
        assert_eq!(got[5], ShapePartBinding::Wheel { bogie: 1, axle: 0 });
    }

    #[test]
    fn shape_without_parts_falls_back_to_whole_body() {
        let names = vec![None, None, None];
        let parents = vec![-1, 0, 1];
        let got = resolve_bindings(&names, &parents);
        assert!(got.iter().all(|b| *b == ShapePartBinding::Body));
        // Every triangle stays in the body group, so nothing is dropped.
        let indices: Vec<u32> = vec![0, 1, 2, 3, 4, 5, 6, 7, 8];
        let bindings = vec![ShapePartBinding::Body; 3];
        let (body, bogies, wheels) = group_triangles(&indices, &bindings);
        assert_eq!(body.len(), 9);
        assert!(bogies.is_empty() && wheels.is_empty());
    }

    #[test]
    fn groups_triangles_by_bogie_and_wheelset() {
        let indices: Vec<u32> = (0..24).collect();
        let bindings = vec![
            ShapePartBinding::Body,
            ShapePartBinding::Bogie(1),
            ShapePartBinding::Bogie(0),
            ShapePartBinding::Wheel { bogie: 0, axle: 1 },
            ShapePartBinding::Body,
            ShapePartBinding::Wheel { bogie: 0, axle: 1 },
            ShapePartBinding::Wheel { bogie: 1, axle: 0 },
            ShapePartBinding::Wheel { bogie: 0, axle: 0 },
        ];
        let (body, bogies, wheels) = group_triangles(&indices, &bindings);
        assert_eq!(body, vec![0, 1, 2, 12, 13, 14]);
        assert_eq!(bogies.len(), 2);
        assert_eq!(bogies[0].0, 0);
        assert_eq!(bogies[1].0, 1);
        assert_eq!(bogies[0].1, vec![6, 7, 8]);
        assert_eq!(bogies[1].1, vec![3, 4, 5]);
        assert_eq!(wheels.len(), 3);
        assert_eq!(wheels[0], (0, 0, vec![21, 22, 23]));
        assert_eq!(wheels[1].0, 0);
        assert_eq!(wheels[1].1, 1);
        assert_eq!(wheels[1].2, vec![9, 10, 11, 15, 16, 17]);
        assert_eq!(wheels[2], (1, 0, vec![18, 19, 20]));
        // Total triangles preserved.
        let total = body.len()
            + bogies.iter().map(|(_, t)| t.len()).sum::<usize>()
            + wheels.iter().map(|(_, _, t)| t.len()).sum::<usize>();
        assert_eq!(total, indices.len());
    }

    #[test]
    fn cyclic_hierarchy_does_not_hang() {
        let names = vec![Some("BOGIE1".to_string()), None];
        let parents = vec![1, 0];
        let got = resolve_bindings(&names, &parents);
        assert_eq!(got[0], ShapePartBinding::Bogie(0));
        assert_eq!(got[1], ShapePartBinding::Bogie(0));
    }
}
