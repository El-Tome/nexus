//! L'écran du terminal (spec 10), partagé par le PC et le smartphone : le dessin, les clics
//! et les infobulles. Le PC le montre comme l'écran de son bloc ; le smartphone, comme un menu
//! sans bloc, par les crochets d'écran génériques.

use mod_api::{ClientHost, DrawContext, ItemStack};

use crate::crafting;
use crate::programs;
use crate::terminal::{self, Action, Hit, Layout, View};
use crate::terminal_client::{self, full_count, TerminalClient};

/// Dessine le terminal, `origin` étant le coin haut-gauche de l'écran.
pub fn draw(client: &TerminalClient, host: &dyn ClientHost, draw: &mut dyn DrawContext, origin: [f32; 2]) {
    let layout = Layout::of(host);
    let (cells, scroll, max_scroll) = client.cells(layout.columns, layout.rows);
    let (search, focused) = client.search();
    let draft = client.draft();
    let craft = client.craft();
    let status = client.status();
    let share = client.share();
    let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
    let notice = programs::Notice::text(draft.notice).map(|(key, fallback)| tr(key, fallback)).unwrap_or_default();
    let kinds = [tr("nexus.craft.from_stock", "stock"), tr("nexus.craft.made", "fabriqué"), tr("nexus.craft.lacking", "manque")];
    let plan_lines = craft
        .lines
        .iter()
        .map(|(stack, amount, kind)| {
            let label = kinds.get(usize::from(*kind)).cloned().unwrap_or_default();
            (format!("{} × {} ({label})", full_count(*amount), host.hover_name(stack)), *kind)
        })
        .collect();
    let mut plan = crafting::plan_text(craft.status).map(|(key, fallback)| tr(key, fallback)).unwrap_or_default();
    if craft.status == crafting::plan_state::READY {
        plan = format!("{plan} ({} Mo)", full_count(craft.ram));
    }
    let orders = status
        .orders
        .iter()
        .map(|(id, stack, amount, state, remaining)| {
            let (key, fallback) = crafting::order_text(*state);
            format!("n°{id} : {} × {} — {}, {remaining}", full_count(*amount), host.hover_name(stack), tr(key, fallback))
        })
        .collect();
    let labels = terminal::Labels {
        inventory: tr("container.inventory", "Inventaire"),
        write: tr("nexus.terminal.write", "Écrire"),
        clear: tr("nexus.terminal.clear", "Vider"),
        mode: if draft.processing { tr("nexus.program.machine", "Machine") } else { tr("nexus.program.crafting", "Établi") },
        chance: if draft.chance < 100 { format!("{} % ×{}", draft.chance, draft.max_tries) } else { format!("{} %", draft.chance) },
        notice,
        compute: tr("nexus.craft.compute", "Calculer"),
        launch: tr("nexus.craft.launch", "Lancer"),
        plan,
        pick: tr("nexus.craft.pick", "Choisis un objet « + » dans le stock"),
        plan_lines,
        energy: format!("{} : {} FE", tr("nexus.status.energy", "Énergie"), full_count(status.energy)),
        heat: if status.racks.is_empty() {
            String::new()
        } else {
            let temperatures: Vec<String> = status.racks.iter().map(|&(temperature, _)| format!("{} °C", temperature / 10)).collect();
            format!("{} : {}", tr("nexus.status.racks", "Baies"), temperatures.join(", "))
        },
        orders,
        share_owner: if share.owner.is_empty() {
            tr("nexus.share.no_owner", "Sans propriétaire : le premier qui règle le partage le devient")
        } else {
            format!("{} : {}", tr("nexus.share.owner", "Propriétaire"), share.owner)
        },
        share_buttons: [
            tr("nexus.share.invite", "Inviter"),
            tr("nexus.share.join", "Rejoindre"),
            tr("nexus.share.cut", "Couper"),
        ],
        share_message: if share.code > 0 {
            format!("{} : {} (5 min)", tr("nexus.share.code", "Code"), share.code)
        } else {
            share.message.clone()
        },
        share_title: tr("nexus.share.title", "Je partage :"),
        share_cores: format!("{} : {}", tr("nexus.share.cores", "Cœurs"), share.cores),
    };
    let icon = |id: &str| mod_api::Identifier::parse(id).ok().and_then(|id| host.item_key(&id)).and_then(|key| ItemStack::new(key, 1));
    let tab_icons = [
        icon("minecraft:chest"),
        icon("minecraft:crafting_table"),
        icon("nexus:usb_key"),
        icon("minecraft:comparator"),
        icon("nexus:network_server"),
    ];
    let view = View {
        tab: client.tab(),
        tab_icons: &tab_icons,
        labels: &labels,
        search: &search,
        focused,
        sort: client.sort(),
        cells: &cells,
        scroll,
        max_scroll,
        draft: &draft,
        filter: client.filter(),
        craft: &craft,
        status: &status,
        share: &share,
    };
    terminal::draw(layout, draw, origin, &view);
}

/// Un clic hors des emplacements : un onglet, puis ce que montre l'onglet ouvert. Ce qui
/// touche au serveur devient un bouton du menu. Dans le stock, un objet qu'on ne fait que
/// fabriquer (ou Ctrl + clic sur un objet fabricable) ouvre l'onglet craft.
/// `at` est relatif au coin de l'écran. Renvoie l'action à envoyer au serveur, s'il y en a une.
pub fn click(client: &TerminalClient, host: &dyn ClientHost, at: [f32; 2], right: bool) -> Option<i32> {
    let layout = Layout::of(host);
    let hit = layout.hit(at, client.tab());
    client.focus(hit == Hit::Search);
    match hit {
        Hit::Search | Hit::Nothing | Hit::PlanLine(_) | Hit::Order(_) | Hit::ShareMessage => None,
        // Les résultats ne se règlent qu'en mode machine ; un clic droit ajoute 16.
        Hit::Result(index) if client.draft().processing => Action::DraftCell(9 + index + if right { 16 } else { 0 }).id(),
        Hit::Result(_) => None,
        Hit::Mode => Action::ToggleMode.id(),
        Hit::Chance if client.draft().processing && right => Action::NextMaxTries.id(),
        Hit::Chance if client.draft().processing => Action::NextChance.id(),
        Hit::Chance => None,
        Hit::ContinueOrder(index) => {
            let order = client.status().orders.get(index).map(|(id, ..)| *id)?;
            Action::ContinueOrder(u32::try_from(order).ok()?).id()
        }
        Hit::Tab(tab) => {
            client.set_tab(tab);
            None
        }
        Hit::Filter => {
            client.next_filter();
            None
        }
        // En mode machine, maj + clic sur un ingrédient choisit sa face.
        Hit::DraftCell(index) if client.draft().processing && host.modifiers().shift() => Action::DraftCell(index + 32).id(),
        Hit::DraftCell(index) => Action::DraftCell(index + if right { 16 } else { 0 }).id(),
        Hit::Write => Action::Write.id(),
        Hit::ClearDraft => Action::ClearDraft.id(),
        Hit::Amount(delta) => {
            client.add_amount(delta);
            None
        }
        Hit::Compute => {
            let amount = client.craft().amount;
            Action::Compute(u32::try_from(amount).unwrap_or(u32::MAX)).id()
        }
        Hit::Launch => Action::Launch.id(),
        Hit::CancelOrder(index) => {
            let order = client.status().orders.get(index).map(|(id, ..)| *id)?;
            Action::CancelOrder(u32::try_from(order).ok()?).id()
        }
        Hit::ShareButton(0) => Action::Share(terminal::share_op::INVITE, 0).id(),
        Hit::ShareButton(1) => {
            // Le code se tape dans le champ de recherche.
            let digits: String = client.search().0.chars().filter(char::is_ascii_digit).collect();
            let code = digits.parse::<u32>().ok().filter(|&code| code < 1 << 23)?;
            Action::Share(terminal::share_op::JOIN, code).id()
        }
        Hit::ShareButton(_) => Action::Share(terminal::share_op::CUT, 0).id(),
        Hit::Cores(delta) => {
            let op = if delta > 0 { terminal::share_op::CORES_UP } else { terminal::share_op::CORES_DOWN };
            Action::Share(op, 0).id()
        }
        Hit::ShareItem(index) => {
            let shared = client.share().items.len();
            let index = u32::try_from(index).ok()?;
            if index as usize >= shared {
                // La case « + » : l'objet porté par la souris.
                Action::Share(terminal::share_op::ADD, 0).id()
            } else if host.modifiers().shift() {
                Action::Share(terminal::share_op::REMOVE, index).id()
            } else if right {
                Action::Share(terminal::share_op::NEXT_CAP, index).id()
            } else {
                Action::Share(terminal::share_op::TOGGLE_WRITE, index).id()
            }
        }
        Hit::Sort => {
            client.next_sort();
            None
        }
        Hit::Scrollbar(ratio) => {
            let (_, _, max_scroll) = client.cells(layout.columns, layout.rows);
            client.scroll_to((ratio * max_scroll as f32).round() as u32);
            None
        }
        Hit::Cell(index) => {
            let (cells, ..) = client.cells(layout.columns, layout.rows);
            let action = match cells.get(index as usize) {
                None => Action::Deposit,
                Some(cell) if cell.craftable && (cell.count == 0 || host.modifiers().control()) => {
                    client.select(cell.key);
                    Action::Select(cell.key)
                }
                Some(cell) if cell.count == 0 => return None,
                Some(cell) if host.modifiers().shift() => Action::TakeToInventory(cell.key),
                Some(cell) if right => Action::TakeHalf(cell.key),
                Some(cell) => Action::TakeStack(cell.key),
            };
            action.id()
        }
    }
}

/// Ce point (relatif au coin de l'écran) tombe-t-il sur le terminal plutôt que sur un
/// emplacement ou hors de l'écran ?
pub fn hits(client: &TerminalClient, host: &dyn ClientHost, at: [f32; 2]) -> bool {
    Layout::of(host).hit(at, client.tab()) != Hit::Nothing
}

/// L'infobulle en `at` (relatif au coin de l'écran).
pub fn tooltip(client: &TerminalClient, host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<String>) {
    let layout = Layout::of(host);
    let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
    match layout.hit(at, client.tab()) {
        Hit::Cell(index) => {
            let (cells, ..) = client.cells(layout.columns, layout.rows);
            if let Some(cell) = cells.get(index as usize) {
                lines.push(cell.name.clone());
                lines.push(format!("× {}", full_count(cell.count)));
                if cell.craftable {
                    lines.push(tr("nexus.craft.craftable", "Fabricable : clic (Ctrl + clic s'il y en a)"));
                }
            }
        }
        Hit::Tab(tab) => lines.push(match tab {
            terminal_client::Tab::Stock => tr("nexus.terminal.tab.stock", "Stock"),
            terminal_client::Tab::Craft => tr("nexus.terminal.tab.craft", "Craft"),
            terminal_client::Tab::Programs => tr("nexus.terminal.tab.programs", "Programmes"),
            terminal_client::Tab::Status => tr("nexus.terminal.tab.status", "État"),
            terminal_client::Tab::Share => tr("nexus.terminal.tab.share", "Partage entre amis"),
        }),
        Hit::ShareButton(0) => lines.push(tr("nexus.share.invite_help", "Donne un code à transmettre à un ami (5 minutes)")),
        Hit::ShareButton(1) => lines.push(tr("nexus.share.join_help", "Tapez le code de l'ami dans le champ en haut, puis cliquez")),
        Hit::ShareButton(_) => lines.push(tr("nexus.share.cut_help", "Coupe tous les liens : les lots partis finissent")),
        Hit::Cores(_) => lines.push(tr("nexus.share.cores_help", "Les cœurs de calcul prêtés à chaque ami")),
        Hit::ShareMessage => {
            // Le message entier, coupé en lignes d'une cinquantaine de caractères.
            let mut line = String::new();
            for word in client.share().message.split(' ') {
                if !line.is_empty() && line.chars().count() + word.chars().count() > 50 {
                    lines.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        Hit::ShareItem(index) => match client.share().items.get(index) {
            Some((stack, write, cap)) => {
                lines.push(host.hover_name(stack));
                lines.push(if *write {
                    tr("nexus.share.write", "Lecture et écriture : l'ami y range aussi")
                } else {
                    tr("nexus.share.read", "Lecture seule : l'ami le voit et le prend")
                });
                lines.push(if *cap > 0 {
                    format!("{} : {cap}", tr("nexus.share.cap", "Plafond"))
                } else {
                    tr("nexus.share.no_cap", "Sans plafond")
                });
                lines.push(tr("nexus.share.item_help", "Clic : lecture/écriture ; droit : plafond ; maj : retirer"));
            }
            None => lines.push(tr("nexus.share.add_help", "Clic avec un objet : le partager (lecture seule)")),
        },
        Hit::Filter => lines.push(match client.filter() {
            terminal_client::Filter::All => tr("nexus.terminal.filter.all", "Tout : en stock et fabricable"),
            terminal_client::Filter::InStock => tr("nexus.terminal.filter.stock", "En stock"),
            terminal_client::Filter::Craftable => tr("nexus.terminal.filter.craftable", "Fabricable"),
        }),
        Hit::DraftCell(index) => {
            let draft = client.draft();
            if let Some(stack) = draft.grid.get(index as usize).cloned().flatten() {
                lines.push(host.hover_name(&stack));
                if draft.processing {
                    let face = draft.faces.get(index as usize).copied().unwrap_or(0);
                    let name = if face == 0 {
                        tr("nexus.program.face.auto", "la face qui touche l'automate")
                    } else {
                        tr(crate::programs::FACE_KEYS[usize::from(face - 1)].0, crate::programs::FACE_KEYS[usize::from(face - 1)].1)
                    };
                    lines.push(format!("{} : {name}", tr("nexus.program.face", "Entre par")));
                    lines.push(tr("nexus.program.face_help", "Maj + clic : changer la face de la machine"));
                }
            } else {
                lines.push(tr("nexus.program.cell", "Clic avec un objet : le copier ici"));
            }
        }
        Hit::Result(index) => {
            let draft = client.draft();
            match draft.outputs.get(index as usize).cloned().flatten() {
                Some(stack) => lines.push(format!("{} × {}", stack.count(), host.hover_name(&stack))),
                None if draft.processing => lines.push(tr("nexus.program.output", "Clic avec un objet : un résultat")),
                None => {}
            }
        }
        Hit::Mode => lines.push(tr("nexus.program.mode_help", "Établi : une recette pour un fabricateur. Machine : un traitement pour un automate")),
        Hit::Chance => {
            lines.push(tr("nexus.program.chance_help", "La chance qu'un essai donne ses résultats"));
            lines.push(tr("nexus.program.max_tries_help", "Clic droit : essais max (×3, ×5, ×10, ×20 les essais prévus)"));
        }
        Hit::ContinueOrder(_) => lines.push(tr("nexus.order.continue", "Continuer : autant d'essais que prévu au départ")),
        Hit::Write => lines.push(tr("nexus.program.write_help", "Écrit la recette sur une clé vierge de l'inventaire")),
        Hit::CancelOrder(_) => lines.push(tr("nexus.order.cancel", "Annuler : tout revient au stock")),
        Hit::Order(index) => {
            if let Some((id, stack, amount, state, remaining)) = client.status().orders.get(index) {
                let (key, fallback) = crafting::order_text(*state);
                lines.push(format!("n°{id} : {} × {}", full_count(*amount), host.hover_name(stack)));
                lines.push(tr(key, fallback));
                lines.push(format!("{} : {remaining}", tr("nexus.order.remaining", "Crafts restants")));
            }
        }
        _ => {}
    }
}
