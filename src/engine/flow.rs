//! Répartition du débit : partage max-min entre les transferts qui se partagent des câbles
//! (spec 1.4).
//!
//! Calcul pur, en entiers, déterministe : il peut tourner sur un worker.

use std::collections::{BTreeMap, BTreeSet};

use crate::topology::Pos;

/// Débit alloué à un transfert.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    /// Aucun câble entre les deux appareils (même appareil, ou appareils collés) : rien ne
    /// limite le transfert.
    Unlimited,
    /// Mo/s, c'est-à-dire objets par seconde.
    PerSecond(u64),
}

/// Ce qu'un transfert demande : les câbles qu'il traverse et, s'il en a un, son débit max.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowRequest {
    pub links: Vec<Pos>,
    pub demand: Option<u64>,
}

/// Remplissage progressif : tous les transferts montent ensemble ; quand un câble est saturé,
/// ceux qui le traversent s'arrêtent et les autres continuent avec ce qui reste. Le reste d'une
/// division va aux premiers transferts, dans l'ordre de la liste.
pub fn allocate(requests: &[FlowRequest], capacity: impl Fn(Pos) -> u64) -> Vec<Rate> {
    let mut rates = vec![0u64; requests.len()];
    let mut frozen = vec![false; requests.len()];
    let mut remaining: BTreeMap<Pos, u64> = BTreeMap::new();
    let mut users: BTreeMap<Pos, Vec<usize>> = BTreeMap::new();
    let mut result = vec![Rate::PerSecond(0); requests.len()];
    let mut links_of: Vec<Vec<Pos>> = Vec::with_capacity(requests.len());

    for (index, request) in requests.iter().enumerate() {
        let links: Vec<Pos> = request.links.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        if links.is_empty() {
            result[index] = request.demand.map_or(Rate::Unlimited, Rate::PerSecond);
            frozen[index] = true;
        } else if request.demand == Some(0) {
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
            if let (false, Some(demand)) = (frozen[index], request.demand) {
                step = step.min(demand - rates[index]);
            }
        }
        if step == u64::MAX {
            break;
        }
        let counts: Vec<(Pos, u64)> = users.keys().map(|&link| (link, active(&link))).collect();
        for (link, count) in counts {
            *remaining.get_mut(&link).expect("chaque câble utilisé a un reste") -= step * count;
        }
        for (index, rate) in rates.iter_mut().enumerate() {
            if !frozen[index] {
                *rate += step;
            }
        }
        // Un câble qui ne peut plus donner 1 Mo/s à chacun fige ses transferts ; un transfert qui
        // a atteint sa demande aussi. Chaque tour en fige au moins un.
        let saturated: Vec<Pos> =
            users.keys().copied().filter(|link| remaining[link] < active(link)).collect();
        for link in saturated {
            for &user in &users[&link] {
                frozen[user] = true;
            }
        }
        for (index, request) in requests.iter().enumerate() {
            if request.demand.is_some_and(|demand| rates[index] >= demand) {
                frozen[index] = true;
            }
        }
    }

    // Le reste des divisions : +1 Mo/s aux premiers transferts tant que leurs câbles le permettent.
    for (index, links) in links_of.iter().enumerate() {
        if links.is_empty() || requests[index].demand.is_some_and(|demand| rates[index] >= demand) {
            continue;
        }
        if links.iter().all(|link| remaining[link] > 0) {
            for link in links {
                *remaining.get_mut(link).expect("câble connu") -= 1;
            }
            rates[index] += 1;
        }
    }

    for (index, links) in links_of.iter().enumerate() {
        if !links.is_empty() {
            result[index] = Rate::PerSecond(rates[index]);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(x: i32) -> Pos {
        Pos::new(x, 0, 0)
    }

    fn request(links: &[i32], demand: Option<u64>) -> FlowRequest {
        FlowRequest { links: links.iter().map(|&x| link(x)).collect(), demand }
    }

    #[test]
    fn two_transfers_share_a_saturated_cable_equally() {
        let rates = allocate(&[request(&[1, 2], None), request(&[2, 3], None)], |_| 10);
        assert_eq!(rates, [Rate::PerSecond(5), Rate::PerSecond(5)]);
    }

    #[test]
    fn a_small_demand_leaves_the_rest_to_the_others() {
        let rates = allocate(&[request(&[1], Some(2)), request(&[1], None)], |_| 10);
        assert_eq!(rates, [Rate::PerSecond(2), Rate::PerSecond(8)]);
    }

    #[test]
    fn the_bottleneck_of_one_transfer_frees_capacity_for_another() {
        // Le premier passe par un câble lent (10) ; le second n'utilise que le rapide (100).
        let capacity = |pos: Pos| if pos.x == 1 { 10 } else { 100 };
        let rates = allocate(&[request(&[1, 2], None), request(&[2], None)], capacity);
        assert_eq!(rates, [Rate::PerSecond(10), Rate::PerSecond(90)]);
    }

    #[test]
    fn an_odd_capacity_gives_the_remainder_to_the_first() {
        let rates = allocate(&[request(&[1], None), request(&[1], None), request(&[1], None)], |_| 10);
        assert_eq!(rates, [Rate::PerSecond(4), Rate::PerSecond(3), Rate::PerSecond(3)]);
    }

    #[test]
    fn no_cable_means_no_limit() {
        let rates = allocate(&[request(&[], None), request(&[], Some(7))], |_| 10);
        assert_eq!(rates, [Rate::Unlimited, Rate::PerSecond(7)]);
    }
}
