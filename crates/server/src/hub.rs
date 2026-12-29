//! Conexões WebSocket abertas e entrega de eventos.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use mental_protocol::{Id, ServerEvent, Status};
use parking_lot::Mutex;
use tokio::sync::mpsc;

pub type ConnId = u64;

struct Conn {
    user_id: Id,
    session_id: Id,
    idle: bool,
    tx: mpsc::Sender<ServerEvent>,
}

#[derive(Default)]
struct Inner {
    conns: HashMap<ConnId, Conn>,
    users: HashMap<Id, HashSet<ConnId>>,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    next: AtomicU64,
}

impl Hub {
    pub fn add(&self, user_id: Id, session_id: Id, tx: mpsc::Sender<ServerEvent>) -> ConnId {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let mut g = self.inner.lock();
        g.conns.insert(id, Conn { user_id, session_id, idle: false, tx });
        g.users.entry(user_id).or_default().insert(id);
        id
    }

    pub fn remove(&self, conn: ConnId) {
        let mut g = self.inner.lock();
        if let Some(c) = g.conns.remove(&conn)
            && let Some(set) = g.users.get_mut(&c.user_id)
        {
            set.remove(&conn);
            if set.is_empty() {
                g.users.remove(&c.user_id);
            }
        }
    }

    /// Fecha as conexões de sessões revogadas.
    pub fn drop_sessions(&self, user_id: Id, keep: impl Fn(Id) -> bool) {
        let mut g = self.inner.lock();
        let ids: Vec<ConnId> = g
            .users
            .get(&user_id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|id| g.conns.get(id).is_some_and(|c| !keep(c.session_id)))
            .collect();
        for id in ids {
            if let Some(c) = g.conns.remove(&id) {
                let _ = c.tx.try_send(ServerEvent::InvalidSession);
            }
            if let Some(set) = g.users.get_mut(&user_id) {
                set.remove(&id);
            }
        }
        if g.users.get(&user_id).is_some_and(HashSet::is_empty) {
            g.users.remove(&user_id);
        }
    }

    pub fn send_conn(&self, conn: ConnId, ev: ServerEvent) {
        let mut g = self.inner.lock();
        deliver(&mut g, conn, ev);
    }

    pub fn send_user(&self, user_id: Id, ev: ServerEvent) {
        self.send_users(std::iter::once(user_id), &ev);
    }

    pub fn send_users(&self, users: impl IntoIterator<Item = Id>, ev: &ServerEvent) {
        let mut g = self.inner.lock();
        for u in users {
            let ids: Vec<ConnId> = g.users.get(&u).into_iter().flatten().copied().collect();
            for id in ids {
                deliver(&mut g, id, ev.clone());
            }
        }
    }

    pub fn is_connected(&self, user_id: Id) -> bool {
        self.inner.lock().users.contains_key(&user_id)
    }

    pub fn set_idle(&self, conn: ConnId, idle: bool) {
        if let Some(c) = self.inner.lock().conns.get_mut(&conn) {
            c.idle = idle;
        }
    }

    /// Presença que os outros veem.
    pub fn presence(&self, user_id: Id, preferred: Status) -> Status {
        let g = self.inner.lock();
        let Some(set) = g.users.get(&user_id) else { return Status::Offline };
        match preferred {
            Status::Invisible | Status::Offline => Status::Offline,
            Status::Online if set.iter().all(|c| g.conns.get(c).is_some_and(|c| c.idle)) => Status::Idle,
            s => s,
        }
    }
}

/// Um cliente que não consome os eventos é desconectado (a fila fecha).
fn deliver(g: &mut Inner, conn: ConnId, ev: ServerEvent) {
    let full = match g.conns.get(&conn) {
        Some(c) => c.tx.try_send(ev).is_err(),
        None => false,
    };
    if full && let Some(c) = g.conns.remove(&conn) {
        if let Some(set) = g.users.get_mut(&c.user_id) {
            set.remove(&conn);
            if set.is_empty() {
                g.users.remove(&c.user_id);
            }
        }
    }
}
