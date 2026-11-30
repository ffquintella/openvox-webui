//! Single-use, short-lived tickets for EventSource, which cannot send an
//! Authorization header. A ticket replaces the access token in the URL, so no
//! reusable credential reaches access logs or proxies.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::auth::AuthUser;

pub const TTL: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 10_000;

type Tickets = Mutex<HashMap<String, (AuthUser, Instant)>>;

fn tickets() -> &'static Tickets {
    static TICKETS: OnceLock<Tickets> = OnceLock::new();
    TICKETS.get_or_init(Default::default)
}

/// Issues a ticket for `user`; `None` when too many are pending.
pub fn issue(user: AuthUser) -> Option<String> {
    let mut map = tickets().lock().ok()?;
    let now = Instant::now();
    map.retain(|_, (_, at)| now.duration_since(*at) < TTL);
    if map.len() >= MAX_PENDING {
        return None;
    }
    let ticket = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    map.insert(ticket.clone(), (user, now));
    Some(ticket)
}

/// Consumes a ticket: valid once, within the TTL.
pub fn redeem(ticket: &str) -> Option<AuthUser> {
    let (user, at) = tickets().lock().ok()?.remove(ticket)?;
    (Instant::now().duration_since(at) < TTL).then_some(user)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> AuthUser {
        AuthUser {
            id: Uuid::new_v4(),
            organization_id: Uuid::new_v4(),
            username: "u".into(),
            email: "u@x".into(),
            session_id: "s".into(),
            roles: vec![],
            role_ids: vec![],
        }
    }

    #[test]
    fn a_ticket_works_once() {
        let u = user();
        let t = issue(u.clone()).unwrap();
        assert_eq!(redeem(&t).unwrap().id, u.id);
        assert!(redeem(&t).is_none());
    }

    #[test]
    fn an_unknown_ticket_is_refused() {
        assert!(redeem("nope").is_none());
    }
}
