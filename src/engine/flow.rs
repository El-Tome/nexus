//! Partage de la bande passante : max-min entre les machines qui travaillent sur les mêmes câbles
//! (spec 1.4).
//!
//! Calcul pur, en entiers, déterministe : il tourne sur un worker. Les unités sont celles de
//! l'appelant (le moteur compte en Ko/s) ; les câbles sont des indices de la topologie.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::topology::Node;

/// Ce que demande une machine qui travaille : les câbles entre elle et le support qu'elle lit ou
/// écrit (sans doublon), et sa bande passante.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowRequest {
    pub links: Vec<Node>,
    pub demand: u64,
}

/// Un câble pendant le calcul : ce qui n'est pas encore donné aux demandes figées, et combien
/// de demandes non figées le traversent.
struct Link {
    node: Node,
    free: u64,
    open: u64,
    users: Vec<u32>,
}

/// Remplissage progressif : toutes les demandes montent ensemble ; quand un câble est saturé,
/// celles qui le traversent se figent et les autres continuent avec ce qui reste, jusqu'à leur
/// demande. Une demande sans câble l'obtient entière. Le reste d'une division va aux premières
/// demandes, dans l'ordre de la liste.
///
/// Les événements (un câble saturé, une demande satisfaite) sortent d'un tas dans l'ordre de leur
/// niveau. Le niveau d'un câble ne fait que monter quand des demandes se figent : un événement
/// sorti trop tôt est remis à son niveau actuel, au lieu d'en pousser un à chaque changement.
/// Chaque demande se fige une fois : O(Σ longueurs + câbles × log câbles).
///
/// `nodes` borne les indices de câble (le nombre de nœuds de la topologie).
pub fn allocate(nodes: usize, requests: &[FlowRequest], capacity: impl Fn(Node) -> u64) -> Vec<u64> {
    const NONE: u32 = u32::MAX;
    let mut granted = vec![0u64; requests.len()];
    let mut frozen = vec![false; requests.len()];
    let mut links: Vec<Link> = Vec::new();
    let mut slot_of: Vec<u32> = vec![NONE; nodes];
    let mut links_of: Vec<Vec<u32>> = Vec::with_capacity(requests.len());

    for (index, request) in requests.iter().enumerate() {
        let mut own = Vec::with_capacity(request.links.len());
        for &node in &request.links {
            let entry = &mut slot_of[node as usize];
            if *entry == NONE {
                links.push(Link { node, free: capacity(node), open: 0, users: Vec::new() });
                *entry = (links.len() - 1) as u32;
            }
            own.push(*entry);
        }
        if own.is_empty() {
            granted[index] = request.demand;
            frozen[index] = true;
        } else if request.demand == 0 {
            frozen[index] = true;
        } else {
            for &slot in &own {
                let link = &mut links[slot as usize];
                link.open += 1;
                link.users.push(index as u32);
            }
        }
        links_of.push(own);
    }

    // (niveau, 0 = demande satisfaite / 1 = câble saturé, indice)
    let mut events: BinaryHeap<Reverse<(u64, u8, u32)>> = BinaryHeap::new();
    for (index, request) in requests.iter().enumerate() {
        if !frozen[index] {
            events.push(Reverse((request.demand, 0, index as u32)));
        }
    }
    for (slot, link) in links.iter().enumerate() {
        if link.open > 0 {
            events.push(Reverse((link.free / link.open, 1, slot as u32)));
        }
    }

    // Fige une demande à `level` : ses câbles lui donnent `level` et perdent un utilisateur.
    let freeze = |index: usize, level: u64, granted: &mut Vec<u64>, frozen: &mut Vec<bool>, links: &mut Vec<Link>| {
        granted[index] = level;
        frozen[index] = true;
        for &slot in &links_of[index] {
            let link = &mut links[slot as usize];
            link.free -= level;
            link.open -= 1;
        }
    };

    while let Some(Reverse((level, kind, index))) = events.pop() {
        if kind == 0 {
            if !frozen[index as usize] {
                freeze(index as usize, level, &mut granted, &mut frozen, &mut links);
            }
            continue;
        }
        let link = &mut links[index as usize];
        if link.open == 0 {
            continue;
        }
        let current = link.free / link.open;
        if current > level {
            events.push(Reverse((current, 1, index)));
            continue;
        }
        let users: Vec<u32> = std::mem::take(&mut link.users);
        for user in users {
            if !frozen[user as usize] {
                freeze(user as usize, level, &mut granted, &mut frozen, &mut links);
            }
        }
    }

    // Le reste des divisions : +1 aux premières demandes tant que leurs câbles le permettent.
    for (index, own) in links_of.iter().enumerate() {
        if own.is_empty() || granted[index] >= requests[index].demand {
            continue;
        }
        if own.iter().all(|&slot| links[slot as usize].free > 0) {
            for &slot in own {
                links[slot as usize].free -= 1;
            }
            granted[index] += 1;
        }
    }
    debug_assert!(links.iter().all(|link| link.free <= capacity(link.node)));
    granted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(links: &[Node], demand: u64) -> FlowRequest {
        FlowRequest { links: links.to_vec(), demand }
    }

    #[test]
    fn machines_that_fit_get_their_whole_demand() {
        let granted = allocate(4, &[request(&[1, 2], 4), request(&[2, 3], 4)], |_| 10);
        assert_eq!(granted, [4, 4]);
    }

    #[test]
    fn an_overloaded_cable_is_shared_equally() {
        let granted = allocate(4, &[request(&[1, 2], 8), request(&[2, 3], 8)], |_| 10);
        assert_eq!(granted, [5, 5]);
    }

    #[test]
    fn a_small_demand_leaves_the_rest_to_the_others() {
        let granted = allocate(4, &[request(&[1], 2), request(&[1], 20)], |_| 10);
        assert_eq!(granted, [2, 8]);
    }

    #[test]
    fn the_bottleneck_of_one_machine_frees_capacity_for_another() {
        // La première passe par un câble lent (10) ; la seconde n'utilise que le rapide (100).
        let capacity = |node: Node| if node == 1 { 10 } else { 100 };
        let granted = allocate(4, &[request(&[1, 2], 200), request(&[2], 200)], capacity);
        assert_eq!(granted, [10, 90]);
    }

    #[test]
    fn an_odd_capacity_gives_the_remainder_to_the_first() {
        let granted = allocate(4, &[request(&[1], 9), request(&[1], 9), request(&[1], 9)], |_| 10);
        assert_eq!(granted, [4, 3, 3]);
    }

    #[test]
    fn no_cable_means_the_whole_demand() {
        let granted = allocate(4, &[request(&[], 7), request(&[1], 7)], |_| 3);
        assert_eq!(granted, [7, 3]);
    }

    #[test]
    fn a_long_chain_of_bottlenecks_stays_fair() {
        // Trois câbles de 30, 60, 90 ; trois demandes qui s'arrêtent à chacun.
        let capacity = |node: Node| u64::from(node) * 30;
        let requests = [request(&[1, 2, 3], 100), request(&[2, 3], 100), request(&[3], 100)];
        assert_eq!(allocate(4, &requests, capacity), [30, 30, 30]);
        let requests = [request(&[1], 100), request(&[2], 100), request(&[2, 3], 100), request(&[3], 100)];
        assert_eq!(allocate(4, &requests, capacity), [30, 30, 30, 60]);
    }
}
