//! Les calculs lourds (topologie, partage de la bande passante) hors du thread de tick
//! (conception : les workers calculent, le thread de tick applique).

use std::thread::JoinHandle;
use std::time::Duration;

/// Où tournent les calculs lourds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compute {
    /// Sur le thread de tick, avec effet immédiat : déterministe (tests, débogage).
    #[default]
    Inline,
    /// Sur un thread à part dès que le calcul est gros. Le résultat s'applique au premier tick où
    /// il est prêt ; d'ici là, l'ancien état reste actif. Un petit calcul reste immédiat.
    Threads {
        /// Câbles et appareils à partir desquels la topologie part sur un worker.
        topology: usize,
        /// Machines au travail à partir desquelles le partage part sur un worker.
        flow: usize,
    },
}

impl Compute {
    /// Le mode du jeu : sur des threads au-delà de 4 096 câbles et appareils, ou de 64 machines
    /// au travail.
    pub const fn threads() -> Self {
        Compute::Threads { topology: 4_096, flow: 64 }
    }

    pub(crate) fn threads_topology(self, size: usize) -> bool {
        matches!(self, Compute::Threads { topology, .. } if size >= topology)
    }

    pub(crate) fn threads_flow(self, size: usize) -> bool {
        matches!(self, Compute::Threads { flow, .. } if size >= flow)
    }
}

/// Durée des derniers calculs lourds (benchmark, débogage).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerTimes {
    pub topology: Duration,
    pub flow: Duration,
    /// Calculs lancés depuis la création du moteur.
    pub topology_runs: u64,
    pub flow_runs: u64,
}

/// Un calcul lancé sur un thread à part.
#[derive(Debug)]
pub(crate) struct Job<T>(JoinHandle<T>);

impl<T: Send + 'static> Job<T> {
    pub fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let handle = std::thread::Builder::new()
            .name("nexus-worker".to_owned())
            .spawn(work)
            .expect("lancement d'un worker de Nexus");
        Job(handle)
    }

    pub fn is_ready(&self) -> bool {
        self.0.is_finished()
    }

    /// Le résultat, en attendant la fin du calcul si besoin. Une panique du worker remonte ici.
    pub fn wait(self) -> T {
        match self.0.join() {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
