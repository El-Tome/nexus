//! Les paquets entre le serveur et le client.
//!
//! Le terminal reçoit le stock du réseau : une table des types (l'identité de chaque objet, en
//! NBT réseau, envoyée une fois par session) et des quantités. Les actions du joueur passent par
//! les boutons du menu (`menu_button`), pas par un paquet à nous.

use std::sync::{Arc, OnceLock};

use mod_api::{
    payload_schema_leaf, PayloadCodec, PayloadDecodeError, PayloadId, PayloadReader, PayloadWriter,
    Registrar, ToClient, VarInt, VarLong,
};

use crate::terminal_client::TerminalClient;

/// Types ou quantités au plus par paquet : un gros stock part en plusieurs paquets.
pub const MAX_ENTRIES: usize = 2_048;
/// Taille max de l'identité d'un objet (une boîte de shulker pleine tient largement).
const MAX_NBT: usize = 1 << 20;

/// Le stock d'un terminal, ou ce qui en a changé. Les quantités sont plafonnées à `i64::MAX`.
#[derive(Debug, Default)]
pub struct TerminalUpdate {
    /// Oublier ce qu'on savait : une nouvelle session, ou un stock relu en entier.
    pub reset: bool,
    /// (type, identité en NBT réseau), pour les types que ce client ne connaît pas encore.
    pub types: Vec<(u32, Vec<u8>)>,
    /// (type, quantité) ; 0 retire le type de la grille.
    pub counts: Vec<(u32, u64)>,
}

impl PayloadCodec for TerminalUpdate {
    fn encode(&self, out: &mut PayloadWriter) {
        out.bool(self.reset);
        out.list(&self.types, MAX_ENTRIES, |out, (key, nbt)| {
            VarInt(*key as i32).encode(out);
            out.bytes(nbt, MAX_NBT);
        });
        out.list(&self.counts, MAX_ENTRIES, |out, (key, count)| {
            VarInt(*key as i32).encode(out);
            VarLong(i64::try_from(*count).unwrap_or(i64::MAX)).encode(out);
        });
    }

    fn decode(input: &mut PayloadReader<'_>) -> Result<Self, PayloadDecodeError> {
        let reset = input.bool()?;
        let types = input.list(MAX_ENTRIES, |input| {
            let key = VarInt::decode(input)?.0 as u32;
            Ok((key, input.bytes(MAX_NBT)?.to_vec()))
        })?;
        let counts = input.list(MAX_ENTRIES, |input| {
            let key = VarInt::decode(input)?.0 as u32;
            let count = VarLong::decode(input)?.0.max(0) as u64;
            Ok((key, count))
        })?;
        Ok(TerminalUpdate { reset, types, counts })
    }

    fn schema(_: &mut Vec<std::any::TypeId>) -> u64 {
        payload_schema_leaf("nexus:terminal_update/1")
    }
}

static TERMINAL: OnceLock<ToClient<TerminalUpdate>> = OnceLock::new();

/// Le canal du stock vers le terminal, une fois enregistré.
pub fn terminal() -> Option<&'static ToClient<TerminalUpdate>> {
    TERMINAL.get()
}

pub fn register(r: &mut dyn Registrar, client: Arc<TerminalClient>) {
    let mut payloads = r.payload_handlers();
    let mut view = payloads.registrar("1");
    let token = view.play_to_client_typed::<TerminalUpdate>(
        PayloadId("nexus:terminal_update".into()),
        move |update, cx| {
            // Une erreur ici couperait la connexion : un paquet qu'on ne sait pas lire est ignoré.
            match cx.client_host() {
                Ok(host) => client.apply(host, update),
                Err(error) => eprintln!("[nexus] stock reçu hors du client : {error:?}"),
            }
            Ok(())
        },
    );
    let _ = TERMINAL.set(token);
}
