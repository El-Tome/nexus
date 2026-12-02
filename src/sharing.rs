//! Le partage entre amis (spec 11.2), côté jeu : les commandes `/nexus share`.
//!
//! Le joueur A tape `/nexus share invite <position d'un appareil de son réseau>` et reçoit un
//! code, valable 5 minutes ; son ami tape `/nexus share join <position chez lui> <code>`. Les
//! deux réseaux doivent avoir un serveur réseau dans une baie alimentée, et être dans la même
//! dimension (entre dimensions : l'antenne satellite, au jalon 4).
//!
//! Ensuite chacun règle ce qu'il partage, avec tous les amis reliés à son réseau : des objets
//! (`item`, `unitem`), des machines (`machine`, sur le fabricateur ou l'automate visé), des
//! cœurs (`cores`). `cut` coupe les liens du réseau ; `list` les montre, avec leur journal.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use mod_api::ServerHost;
use nexus_engine::{DeviceKind, Engine, ItemShare, LinkError, LinkId, NetworkId, Pos, ResourceKey, ShareEvent, Shares};

use crate::items::ItemTable;
use crate::world::World;

/// Une invitation vaut 5 minutes.
const INVITE_LIFETIME: Duration = Duration::from_secs(300);

/// Les invitations en attente, par code.
#[derive(Default)]
pub struct Invites {
    pending: Mutex<HashMap<u32, Invite>>,
}

struct Invite {
    dimension: String,
    network: NetworkId,
    expires: Instant,
}

impl Invites {
    fn create(&self, dimension: &str, network: NetworkId) -> u32 {
        let mut pending = self.pending.lock().expect("invitations");
        let now = Instant::now();
        pending.retain(|_, invite| invite.expires > now);
        let seed = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos() as u64);
        let mut code = 100_000 + (seed ^ (network.0 << 20)) % 900_000;
        while pending.contains_key(&(code as u32)) {
            code = 100_000 + (code * 7 + 13) % 900_000;
        }
        let code = code as u32;
        pending.insert(code, Invite { dimension: dimension.to_owned(), network, expires: now + INVITE_LIFETIME });
        code
    }

    fn take(&self, code: u32) -> Option<Invite> {
        let invite = self.pending.lock().expect("invitations").remove(&code)?;
        (invite.expires > Instant::now()).then_some(invite)
    }
}

/// Qui règle le partage d'un réseau : son propriétaire (le premier joueur qui l'a réglé, qui le
/// devient alors), ou un opérateur. La console règle tout. Renvoie un mot pour le joueur qui
/// vient d'en devenir propriétaire.
pub fn authorize(
    world: &World,
    host: &mut dyn ServerHost,
    dimension: &str,
    pos: Pos,
    player: Option<mod_api::PlayerRef>,
) -> Result<Option<String>, String> {
    let Some(player) = player else { return Ok(None) };
    let operator = player.permission_level(&*host).is_some_and(|level| level >= 2);
    let uuid = player.uuid();
    let owner = world
        .with_level(dimension, |level| {
            let network = network_at(&level.engine, pos)?;
            match level.owners.get(&network) {
                Some(&owner) => Ok(Some(owner)),
                None => {
                    level.owners.insert(network, uuid);
                    level.mark_dirty();
                    Ok::<_, String>(None)
                }
            }
        })
        .ok_or("Niveau pas encore chargé.".to_owned())??;
    match owner {
        None => Ok(Some("Vous êtes maintenant propriétaire de ce réseau : vous seul en réglez le partage.".to_owned())),
        Some(owner) if owner == uuid || operator => Ok(None),
        Some(owner) => {
            let name = host.player(owner).and_then(|other| other.name(&*host)).unwrap_or_else(|| "un autre joueur".to_owned());
            Err(format!("Ce réseau appartient à {name} : lui seul en règle le partage."))
        }
    }
}

/// Le propriétaire d'un réseau, pour `list`.
pub fn owner_of(world: &World, host: &dyn mod_api::Host, dimension: &str, pos: Pos) -> Option<String> {
    let owner = world.with_level(dimension, |level| {
        let network = network_at(&level.engine, pos).ok()?;
        level.owners.get(&network).copied()
    })??;
    Some(host.player(owner).and_then(|player| player.name(host)).unwrap_or_else(|| format!("{owner:032x}")))
}

/// Le réseau de l'appareil en `pos`, avec son identifiant.
fn network_at(engine: &Engine, pos: Pos) -> Result<NetworkId, String> {
    let device = engine.device_at(pos).ok_or("Aucun appareil Nexus à cette position.")?;
    engine.network_id_of(device).ok_or_else(|| "Ce réseau n'a ni baie ni PC : il n'a pas d'identifiant.".to_owned())
}

fn link_error(error: LinkError) -> &'static str {
    match error {
        LinkError::SameNetwork => "C'est le même réseau.",
        LinkError::UnknownNetwork => "Un des deux réseaux n'existe plus.",
        LinkError::NoNetworkServer => "Chaque réseau doit avoir un serveur réseau dans une baie alimentée.",
        LinkError::AlreadyLinked => "Ces deux réseaux sont déjà reliés.",
    }
}

/// Les liens vivants (pas coupés) de ce réseau.
fn live_links(engine: &Engine, network: NetworkId) -> Vec<LinkId> {
    engine.links_of(network).into_iter().filter(|&link| engine.link(link).is_some_and(|link| !link.cut)).collect()
}

/// Change ce que `network` partage, sur tous ses liens vivants.
fn update_shares(engine: &mut Engine, network: NetworkId, change: impl Fn(&mut Shares)) -> usize {
    let links = live_links(engine, network);
    for &link in &links {
        let Some(current) = engine.link(link).and_then(|link| {
            let side = link.networks.iter().position(|&id| id == network)?;
            Some(link.shares[side].clone())
        }) else {
            continue;
        };
        let mut shares = current;
        change(&mut shares);
        engine.set_shares(link, network, shares);
    }
    links.len()
}

pub fn invite(world: &World, dimension: &str, pos: Pos) -> String {
    let network = world.with_level(dimension, |level| {
        let network = network_at(&level.engine, pos)?;
        let index_ok = level.engine.device_at(pos).and_then(|device| level.engine.network_has_network_server(device)).unwrap_or(false);
        if !index_ok {
            return Err(link_error(LinkError::NoNetworkServer).to_owned());
        }
        Ok(network)
    });
    match network {
        Some(Ok(network)) => {
            let code = world.invites.create(dimension, network);
            format!("Code d'invitation : {code} (valable 5 minutes). Votre ami tape /nexus share join <un appareil de son réseau> {code}.")
        }
        Some(Err(message)) => message,
        None => "Niveau pas encore chargé.".to_owned(),
    }
}

pub fn join(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos, code: i64) -> String {
    let Some(invite) = u32::try_from(code).ok().and_then(|code| world.invites.take(code)) else {
        return "Code inconnu ou expiré.".to_owned();
    };
    if invite.dimension != dimension {
        // Entre dimensions : une liaison satellite (spec 11.1), qui montre tout le stock de
        // l'autre côté.
        let mine = match world.with_level(dimension, |level| network_at(&level.engine, pos)) {
            Some(Ok(mine)) => mine,
            Some(Err(error)) => return error,
            None => return "Niveau pas encore chargé.".to_owned(),
        };
        return match world.link_satellite(host, dimension, mine, &invite.dimension, invite.network) {
            Ok(()) => format!(
                "Liaison satellite entre le réseau n°{} ({dimension}) et le réseau n°{} ({}) : chaque terminal voit et prend le stock de l'autre côté.",
                mine.0, invite.network.0, invite.dimension
            ),
            Err(error) => error,
        };
    }
    world
        .with_level(dimension, |level| {
            let mine = network_at(&level.engine, pos)?;
            let link = level.engine.link_networks(invite.network, mine).map_err(|error| link_error(error).to_owned())?;
            level.mark_dirty();
            Ok::<_, String>(format!(
                "Réseaux n°{} et n°{} reliés (lien n°{}). Chacun choisit ce qu'il partage : /nexus share item, machine, cores.",
                invite.network.0, mine.0, link.0
            ))
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

/// Partage un objet (ou change son mode), sur tous les liens du réseau.
pub fn share_item(world: &World, dimension: &str, pos: Pos, key: ResourceKey, write: bool, cap: Option<u128>) -> String {
    world
        .with_level(dimension, |level| {
            let network = network_at(&level.engine, pos)?;
            let links = update_shares(&mut level.engine, network, |shares| {
                shares.items.retain(|share| share.key != key);
                shares.items.push(ItemShare { key, write, cap });
            });
            if links == 0 {
                return Err("Ce réseau n'est relié à aucun ami.".to_owned());
            }
            level.mark_dirty();
            let mode = if write { "lecture et écriture" } else { "lecture seule" };
            let cap = cap.map_or(String::new(), |cap| format!(", plafond {cap}"));
            Ok(format!("{} partagé en {mode}{cap}, avec {links} ami(s).", level.items.name(key)))
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

pub fn unshare_item(world: &World, dimension: &str, pos: Pos, key: ResourceKey) -> String {
    world
        .with_level(dimension, |level| {
            let network = network_at(&level.engine, pos)?;
            update_shares(&mut level.engine, network, |shares| shares.items.retain(|share| share.key != key));
            level.mark_dirty();
            Ok::<_, String>(format!("{} n'est plus partagé.", level.items.name(key)))
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

/// Prête, ou reprend, le fabricateur ou l'automate en `pos`.
pub fn toggle_machine(world: &World, dimension: &str, pos: Pos) -> String {
    world
        .with_level(dimension, |level| {
            let machine = level.engine.device_at(pos).ok_or("Aucun appareil Nexus à cette position.")?;
            let kind = level.engine.device(machine).map(|device| device.kind());
            if !matches!(kind, Some(DeviceKind::Fabricator(_) | DeviceKind::Automate)) {
                return Err("Visez un fabricateur ou un automate.".to_owned());
            }
            let network = network_at(&level.engine, pos)?;
            let lent = live_links(&level.engine, network).iter().any(|&link| {
                level.engine.link(link).is_some_and(|link| {
                    let side = link.networks.iter().position(|&id| id == network).unwrap_or(0);
                    link.shares[side].machines.contains(&machine)
                })
            });
            let links = update_shares(&mut level.engine, network, |shares| {
                if lent {
                    shares.machines.remove(&machine);
                } else {
                    shares.machines.insert(machine);
                }
            });
            if links == 0 {
                return Err("Ce réseau n'est relié à aucun ami.".to_owned());
            }
            level.mark_dirty();
            Ok(if lent { "Machine reprise : vos amis ne l'utilisent plus." } else { "Machine prêtée à vos amis." }.to_owned())
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

pub fn lend_cores(world: &World, dimension: &str, pos: Pos, cores: i64) -> String {
    let cores = u32::try_from(cores.max(0)).unwrap_or(u32::MAX);
    world
        .with_level(dimension, |level| {
            let network = network_at(&level.engine, pos)?;
            let links = update_shares(&mut level.engine, network, |shares| shares.cores = cores);
            if links == 0 {
                return Err("Ce réseau n'est relié à aucun ami.".to_owned());
            }
            level.mark_dirty();
            Ok(format!("{cores} cœur(s) prêté(s) à chaque ami."))
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

pub fn cut(world: &World, host: &mut dyn ServerHost, dimension: &str, pos: Pos) -> String {
    let result = world.with_level(dimension, |level| {
        let network = network_at(&level.engine, pos)?;
        let links = live_links(&level.engine, network);
        for &link in &links {
            level.engine.cut_link(link);
        }
        level.mark_dirty();
        Ok::<_, String>((network, links.len()))
    });
    match result {
        Some(Ok((network, links))) => {
            let satellites = world.cut_satellites(host, dimension, network);
            format!("{links} lien(s) et {satellites} liaison(s) satellite coupé(s). Les lots déjà partis finissent ; rien ne se perd.")
        }
        Some(Err(error)) => error,
        None => "Niveau pas encore chargé.".to_owned(),
    }
}

/// Les liens du réseau : ce que chacun partage, et la fin du journal ; puis ses liaisons
/// satellite.
pub fn list(world: &World, dimension: &str, pos: Pos) -> String {
    let network = world.with_level(dimension, |level| network_at(&level.engine, pos).ok()).flatten();
    let satellites = network.map(|network| world.satellites_of(dimension, network)).unwrap_or_default();
    let mut text = list_links(world, dimension, pos);
    for end in satellites {
        text.push_str(&format!("\nLiaison satellite avec le réseau n°{} ({})", end.remote.0, end.dimension));
    }
    text
}

fn list_links(world: &World, dimension: &str, pos: Pos) -> String {
    world
        .with_level(dimension, |level| {
            let network = network_at(&level.engine, pos)?;
            let engine = &level.engine;
            let items = &level.items;
            let links = engine.links_of(network);
            if links.is_empty() {
                return Ok("Ce réseau n'est relié à aucun ami. /nexus share invite pour inviter.".to_owned());
            }
            let mut lines = Vec::new();
            for id in links {
                let Some(link) = engine.link(id) else { continue };
                let friend = link.other(network).map_or(0, |id| id.0);
                lines.push(format!("Lien n°{} avec le réseau n°{friend}{}", id.0, if link.cut { " (coupé, lots en cours)" } else { "" }));
                for (side, &owner) in link.networks.iter().enumerate() {
                    let who = if owner == network { "Vous partagez" } else { "Il partage" };
                    lines.push(format!("  {who} : {}", describe(&link.shares[side], items)));
                }
                for entry in link.journal.iter().rev().take(8) {
                    let who = if entry.by == network { "vous" } else { "l'ami" };
                    let what = match entry.event {
                        ShareEvent::Took => "a pris",
                        ShareEvent::Stored => "a rangé",
                        ShareEvent::Crafted => "a fait fabriquer",
                    };
                    lines.push(format!("  [tick {}] {who} {what} {} × {}", entry.tick, entry.amount, items.name(entry.key)));
                }
            }
            Ok::<_, String>(lines.join("\n"))
        })
        .map_or_else(|| "Niveau pas encore chargé.".to_owned(), |result| result.unwrap_or_else(|error| error))
}

fn describe(shares: &Shares, items: &ItemTable) -> String {
    let mut parts: Vec<String> = shares
        .items
        .iter()
        .map(|share| {
            let mode = if share.write { "l/é" } else { "lecture" };
            let cap = share.cap.map_or(String::new(), |cap| format!(" ≤ {cap}"));
            format!("{} ({mode}{cap})", items.name(share.key))
        })
        .collect();
    if !shares.machines.is_empty() {
        parts.push(format!("{} machine(s)", shares.machines.len()));
    }
    if shares.cores > 0 {
        parts.push(format!("{} cœur(s)", shares.cores));
    }
    if parts.is_empty() { "rien".to_owned() } else { parts.join(", ") }
}
