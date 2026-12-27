use super::{State, MAX_ENTITIES as MAX_NODES};

pub(super) fn validate(edges: &[Vec<usize>]) -> bool {
    #[derive(Clone, Copy)]
    enum Mark {
        New,
        Visiting,
        Done,
    }

    fn visit(node: usize, edges: &[Vec<usize>], marks: &mut [Mark]) -> bool {
        match marks[node] {
            Mark::Visiting => return false,
            Mark::Done => return true,
            Mark::New => marks[node] = Mark::Visiting,
        }
        let mut seen = [false; MAX_NODES];
        for &dep in &edges[node] {
            if dep >= edges.len() || seen[dep] || !visit(dep, edges, marks) {
                return false;
            }
            seen[dep] = true;
        }
        marks[node] = Mark::Done;
        true
    }

    if !(1..=MAX_NODES).contains(&edges.len()) {
        return false;
    }
    let mut marks = [Mark::New; MAX_NODES];
    (0..edges.len()).all(|i| visit(i, edges, &mut marks))
}

pub(super) fn causes(edges: &[Vec<usize>], states: &[State]) -> Vec<Option<usize>> {
    fn root(
        node: usize,
        edges: &[Vec<usize>],
        states: &[State],
        roots: &mut [Option<usize>],
    ) -> Option<usize> {
        if states[node] != State::Down {
            return None;
        }
        if roots[node].is_none() {
            let cause = edges[node]
                .iter()
                .filter_map(|&dep| root(dep, edges, states, roots))
                .min()
                .unwrap_or(node);
            roots[node] = Some(cause);
        }
        roots[node]
    }

    let mut roots = vec![None; edges.len()];
    for node in 0..edges.len() {
        let _ = root(node, edges, states, &mut roots);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::{causes, validate, State::*};

    #[test]
    fn rejects_invalid_graphs_including_disconnected_cycles() {
        assert!(validate(&[vec![]]));
        assert!(!validate(&[]));
        assert!(!validate(&vec![vec![]; 65]));
        assert!(!validate(&[vec![1]]));
        assert!(!validate(&[vec![1, 2, 1], vec![], vec![]]));
        assert!(!validate(&[vec![0]]));
        assert!(!validate(&[vec![], vec![2], vec![3], vec![1]]));
    }

    #[test]
    fn chooses_the_smallest_root_not_the_first_or_smallest_dependency() {
        let edges = [vec![1, 2], vec![4], vec![3], vec![], vec![]];
        assert!(validate(&edges));
        assert_eq!(
            causes(&edges, &[Down; 5]),
            [Some(3), Some(4), Some(3), Some(3), Some(4)]
        );
    }

    #[test]
    fn only_down_dependencies_propagate_a_cause() {
        let edges = [vec![], vec![0], vec![1], vec![2]];
        for barrier in [Up, Unknown, Stale] {
            assert_eq!(
                causes(&edges, &[Down, barrier, Down, Down]),
                [Some(0), None, Some(2), Some(2)]
            );
        }
    }

    #[test]
    fn dense_dag_at_the_node_limit_shares_one_root() {
        let edges: Vec<Vec<usize>> = (0..64).map(|i| (i + 1..64).collect()).collect();
        assert!(validate(&edges));
        assert_eq!(causes(&edges, &[Down; 64]), [Some(63); 64]);
    }
}
