//! Partage de la bande passante : max-min entre les machines qui travaillent sur les mêmes câbles
//! (spec 1.4).
//!
//! Calcul pur, en entiers, déterministe : il peut tourner sur un worker. Les unités sont celles de
//! l'appelant (le moteur compte en Ko/s).

use std::collections::{BTreeMap, BTreeSet};

use crate::topology::Pos;

/// Ce que demande une machine qui travaille : les câbles entre elle et le support qu'elle lit ou
/// écrit, et sa bande passante.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowRequest {
    pub links: Vec<Pos>,
    pub demand: u64,
}

/// Remplissage progressif : toutes les demandes montent ensemble ; quand un câble est saturé,
/// celles qui le traversent s'arrêtent et les autres continuent avec ce qui reste, jusqu'à leur
/// demande. Une demande sans câble l'obtient entière. Le reste d'une division va aux premières
/// demandes, dans l'ordre de la liste.
pub fn allocate(requests: &[FlowRequest], capacity: impl Fn(Pos) -> u64) -> Vec<u64> {
    let mut granted = vec![0u64; requests.len()];
    let mut frozen = vec![false; requests.len()];
    let mut remaining: BTreeMap<Pos, u64> = BTreeMap::new();
    let mut users: BTreeMap<Pos, Vec<usize>> = BTreeMap::new();
    let mut links_of: Vec<Vec<Pos>> = Vec::with_capacity(requests.len());

    for (index, request) in requests.iter().enumerate() {
        let links: Vec<Pos> = request.links.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        if links.is_empty() {
            granted[index] = request.demand;
        }
        if links.is_empty() || request.demand == 0 {
            frozen[index] = true;
        }
        for &link in &links {
            remaining.entry(link).or_insert_with(|| capacity(link));
            users.entry(link).or_default().push(index);
        }
        links_of.push(links);
    }

    loop {
        let active = |link: &Pos| users[link].iter().filter(|&&user| !frozen[user]).count() as u64;
        let mut step = u64::MAX;
        for link in users.keys() {
            let count = active(link);
            if count > 0 {
                step = step.min(remaining[link] / count);
            }
        }
        for (index, request) in requests.iter().enumerate() {
            if !frozen[index] {
                step = step.min(request.demand - granted[index]);
            }
        }
        if step == u64::MAX {
            break;
        }
        let counts: Vec<(Pos, u64)> = users.keys().map(|&link| (link, active(&link))).collect();
        for (link, count) in counts {
            *remaining.get_mut(&link).expect("chaque câble utilisé a un reste") -= step * count;
        }
        for (index, amount) in granted.iter_mut().enumerate() {
            if !frozen[index] {
                *amount += step;
            }
        }
        // Un câble qui ne peut plus donner une unité à chacun fige ses demandes ; une demande
        // satisfaite aussi. Chaque tour en fige au moins une.
        let saturated: Vec<Pos> =
            users.keys().copied().filter(|link| remaining[link] < active(link)).collect();
        for link in saturated {
            for &user in &users[&link] {
                frozen[user] = true;
            }
        }
        for (index, request) in requests.iter().enumerate() {
            if granted[index] >= request.demand {
                frozen[index] = true;
            }
        }
    }

    // Le reste des divisions : +1 aux premières demandes tant que leurs câbles le permettent.
    for (index, links) in links_of.iter().enumerate() {
        if links.is_empty() || granted[index] >= requests[index].demand {
            continue;
        }
        if links.iter().all(|link| remaining[link] > 0) {
            for link in links {
                *remaining.get_mut(link).expect("câble connu") -= 1;
            }
            granted[index] += 1;
        }
    }
    granted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(x: i32) -> Pos {
        Pos::new(x, 0, 0)
    }

    fn request(links: &[i32], demand: u64) -> FlowRequest {
        FlowRequest { links: links.iter().map(|&x| link(x)).collect(), demand }
    }

    #[test]
    fn machines_that_fit_get_their_whole_demand() {
        let granted = allocate(&[request(&[1, 2], 4), request(&[2, 3], 4)], |_| 10);
        assert_eq!(granted, [4, 4]);
    }

    #[test]
    fn an_overloaded_cable_is_shared_equally() {
        let granted = allocate(&[request(&[1, 2], 8), request(&[2, 3], 8)], |_| 10);
        assert_eq!(granted, [5, 5]);
    }

    #[test]
    fn a_small_demand_leaves_the_rest_to_the_others() {
        let granted = allocate(&[request(&[1], 2), request(&[1], 20)], |_| 10);
        assert_eq!(granted, [2, 8]);
    }

    #[test]
    fn the_bottleneck_of_one_machine_frees_capacity_for_another() {
        // La première passe par un câble lent (10) ; la seconde n'utilise que le rapide (100).
        let capacity = |pos: Pos| if pos.x == 1 { 10 } else { 100 };
        let granted = allocate(&[request(&[1, 2], 200), request(&[2], 200)], capacity);
        assert_eq!(granted, [10, 90]);
    }

    #[test]
    fn an_odd_capacity_gives_the_remainder_to_the_first() {
        let granted = allocate(&[request(&[1], 9), request(&[1], 9), request(&[1], 9)], |_| 10);
        assert_eq!(granted, [4, 3, 3]);
    }

    #[test]
    fn no_cable_means_the_whole_demand() {
        let granted = allocate(&[request(&[], 7), request(&[1], 7)], |_| 3);
        assert_eq!(granted, [7, 3]);
    }
}
