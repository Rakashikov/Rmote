use super::*;

fn split(all: &[(u64, u64, bool)]) -> Tree {
    let mut tree = Tree::Pane(1);
    for (at, new, is_beside) in all {
        tree.split(*at, *new, *is_beside);
    }
    tree
}

/// In hundredths, so that they can be compared.
fn places(tree: &Tree) -> Vec<(u64, [i32; 4])> {
    let hundredths = |part: f32| (part * 100.).round() as i32;
    let places = tree.places().into_iter();
    let places = places.map(|(id, it)| (id, [it.x, it.y, it.width, it.height].map(hundredths)));
    places.collect()
}

#[test]
fn a_pane_is_split_in_halves() {
    let beside = split(&[(1, 2, true)]);
    assert_eq!(
        places(&beside),
        [(1, [0, 0, 50, 100]), (2, [50, 0, 50, 100])]
    );
    let below = split(&[(1, 2, false)]);
    assert_eq!(
        places(&below),
        [(1, [0, 0, 100, 50]), (2, [0, 50, 100, 50])]
    );
}

#[test]
fn the_same_way_again_makes_three_in_a_row() {
    let tree = split(&[(1, 2, true), (1, 3, true)]);
    assert!(matches!(&tree, Tree::Split { parts, .. } if parts.len() == 3));
    assert_eq!(tree.ids(), [1, 3, 2]);
    assert_eq!(
        places(&tree),
        [
            (1, [0, 0, 25, 100]),
            (3, [25, 0, 25, 100]),
            (2, [50, 0, 50, 100])
        ]
    );
}

#[test]
fn the_other_way_makes_a_tree_in_it() {
    let tree = split(&[(1, 2, true), (2, 3, false)]);
    assert_eq!(
        places(&tree),
        [
            (1, [0, 0, 50, 100]),
            (2, [50, 0, 50, 50]),
            (3, [50, 50, 50, 50])
        ]
    );
}

#[test]
fn a_pane_that_goes_leaves_its_place_to_the_others() {
    let mut tree = split(&[(1, 2, true), (2, 3, false), (2, 4, true)]);
    assert!(tree.remove(3));
    // What is left below lies the same way as the rest: it is one row.
    assert!(matches!(&tree, Tree::Split { parts, .. } if parts.len() == 3));
    assert_eq!(
        places(&tree),
        [
            (1, [0, 0, 50, 100]),
            (2, [50, 0, 25, 100]),
            (4, [75, 0, 25, 100])
        ]
    );
    assert!(tree.remove(1));
    assert_eq!(places(&tree), [(2, [0, 0, 50, 100]), (4, [50, 0, 50, 100])]);
}

#[test]
fn the_last_one_stays() {
    let mut tree = split(&[(1, 2, false)]);
    assert!(!tree.remove(9));
    assert!(tree.remove(2));
    assert!(!tree.remove(1));
    assert_eq!(tree, Tree::Pane(1));
}

#[test]
fn an_edge_moves_only_its_two_neighbours() {
    let mut tree = split(&[(1, 2, true), (2, 3, true)]);
    let edges = tree.edges();
    assert_eq!(edges.len(), 2);
    tree.move_edge(&edges[0], 0.3, 0.1);
    assert_eq!(
        places(&tree),
        [
            (1, [0, 0, 30, 100]),
            (2, [30, 0, 45, 100]),
            (3, [75, 0, 25, 100])
        ]
    );
}

#[test]
fn an_edge_in_a_part_moves_within_it() {
    let mut tree = split(&[(1, 2, true), (2, 3, false), (3, 4, true)]);
    let edges = tree.edges();
    let edge = edges.iter().find(|edge| edge.path == [1, 1]).unwrap();
    // It is given where the mouse is in the whole tab.
    tree.move_edge(edge, 0.6, 0.05);
    assert_eq!(places(&tree)[2], (3, [50, 50, 10, 50]));
    assert_eq!(places(&tree)[3], (4, [60, 50, 40, 50]));
}

#[test]
fn an_edge_stops_at_the_least_size() {
    let mut tree = split(&[(1, 2, true)]);
    let edge = tree.edges().remove(0);
    tree.move_edge(&edge, -3., 0.2);
    assert_eq!(places(&tree)[0].1, [0, 0, 20, 100]);
    tree.move_edge(&edge, 7., 0.2);
    assert_eq!(places(&tree)[0].1, [0, 0, 80, 100]);
    // There is no room for two of them: they stay as they are.
    tree.move_edge(&edge, 0.5, 0.6);
    tree.move_edge(&edge, f32::NAN, 0.2);
    assert_eq!(places(&tree)[0].1, [0, 0, 80, 100]);
}

#[test]
fn a_double_click_makes_all_parts_equal() {
    let mut tree = split(&[(1, 2, true), (1, 3, true), (1, 4, true)]);
    let edge = tree.edges().remove(0);
    tree.even_out(&edge);
    let widths: Vec<_> = places(&tree).iter().map(|(_, place)| place[2]).collect();
    assert_eq!(widths, [25; 4]);
}

#[test]
fn one_goes_to_the_neighbour_in_sight() {
    // 1 | 2
    //   | 3
    let mut tree = split(&[(1, 2, true), (2, 3, false)]);
    assert_eq!(tree.next_to(1, Way::Right), Some(2));
    assert_eq!(tree.next_to(3, Way::Left), Some(1));
    assert_eq!(tree.next_to(3, Way::Up), Some(2));
    assert_eq!(tree.next_to(2, Way::Down), Some(3));
    assert_eq!(tree.next_to(1, Way::Left), None);
    assert_eq!(tree.next_to(1, Way::Up), None);
    assert_eq!(tree.next_to(9, Way::Up), None);
    let edge = tree.edges().into_iter().find(|edge| !edge.is_beside);
    // The middle of the left one is beside the lower one now.
    tree.move_edge(&edge.unwrap(), 0.3, 0.1);
    assert_eq!(tree.next_to(1, Way::Right), Some(3));
}

#[test]
fn a_strange_tree_is_refused() {
    let good = split(&[(0, 9, true)]);
    assert!(!good.is_sound(1), "a pane that is not there");
    let part = |share: f32, id: u64| (share, Tree::Pane(id));
    let tree = |parts: Vec<(f32, Tree)>| Tree::Split {
        is_beside: true,
        parts,
    };
    assert!(Tree::Pane(0).is_sound(1));
    assert!(tree(vec![part(0.5, 1), part(0.5, 0)]).is_sound(2));
    assert!(!tree(vec![part(0.5, 0), part(0.5, 0)]).is_sound(2));
    assert!(!tree(vec![part(0.5, 0)]).is_sound(1));
    assert!(!tree(vec![part(0.5, 0), part(0.5, 1)]).is_sound(3));
    for share in [0., -1., f32::NAN, f32::INFINITY, 0.9] {
        assert!(!tree(vec![part(share, 0), part(0.5, 1)]).is_sound(2));
    }
    let many = tree((0..9).map(|id| part(1. / 9., id)).collect());
    assert!(!many.is_sound(9));
    assert!(!tree(vec![]).is_sound(0));
}

#[test]
fn a_part_whose_panes_are_all_gone_leaves_no_hole() {
    let mut tree = Tree::Split {
        is_beside: true,
        parts: vec![
            (0.5, Tree::Pane(1)),
            (
                0.5,
                Tree::Split {
                    is_beside: false,
                    parts: vec![(0.5, Tree::Pane(0)), (0.5, Tree::Pane(0))],
                },
            ),
        ],
    };
    assert!(tree.remove(0));
    assert_eq!(tree, Tree::Pane(1));
}
