use super::{Duration, Error, Instant, StatusCode, failure};
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use sha2::Sha256;
use std::{collections::HashMap, sync::LazyLock};
use subtle::ConstantTimeEq;

const GRANT_TTL: Duration = Duration::from_secs(30 * 60);
const WINDOW: Duration = Duration::from_secs(60);
const SESSION_LIMIT: usize = 64;
const MAX_FAILURES: u8 = 5;

// Room verifiers only live in this process. Bind each one to its room and a
// fresh process secret so a verifier alone cannot be used to test guesses.
static KEY: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut key = [0; 32];
    OsRng.fill_bytes(&mut key);
    key
});
fn verifier(id: &str, secret: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(&*KEY).expect("32-byte HMAC key");
    mac.update(id.as_bytes());
    mac.update(secret.as_bytes());
    mac.finalize().into_bytes().into()
}

pub(super) struct Gate {
    verifier: [u8; 32],
    grants: HashMap<String, Instant>,
    failures: HashMap<String, (Instant, u8)>,
}
impl Gate {
    pub(super) fn new(id: &str, secret: &str) -> Result<Option<Self>, Error> {
        if secret.is_empty() {
            return Ok(None);
        }
        if secret.chars().count() > 128 {
            return Err(Error::bad("invalid_room_secret"));
        }
        Ok(Some(Self {
            verifier: verifier(id, secret),
            grants: HashMap::new(),
            failures: HashMap::new(),
        }))
    }
    pub(super) fn allows(&self, session: &str) -> bool {
        self.grants
            .get(session)
            .is_some_and(|t| t.elapsed() < GRANT_TTL)
    }
    pub(super) fn refresh(&mut self, session: &str) {
        if let Some(time) = self.grants.get_mut(session) {
            *time = Instant::now();
        }
    }
    pub(super) fn admit(&mut self, id: &str, session: String, secret: &str) -> Result<(), Error> {
        self.failures.retain(|_, (t, _)| t.elapsed() < WINDOW);
        if self
            .failures
            .get(&session)
            .is_some_and(|(_, n)| *n >= MAX_FAILURES)
            || (!self.failures.contains_key(&session) && self.failures.len() >= SESSION_LIMIT)
        {
            return Err(failure(StatusCode::TOO_MANY_REQUESTS, "admission_busy"));
        }
        if !bool::from(self.verifier.ct_eq(&verifier(id, secret))) {
            self.failures
                .entry(session)
                .or_insert_with(|| (Instant::now(), 0))
                .1 += 1;
            return Err(failure(StatusCode::LOCKED, "incorrect_room_secret"));
        }
        self.failures.remove(&session);
        self.grants.retain(|_, t| t.elapsed() < GRANT_TTL);
        if self.grants.len() >= SESSION_LIMIT {
            // Active connections refresh on heartbeat. Give a new arrival the
            // slot of the session least recently present in the room.
            if let Some(oldest) = self
                .grants
                .iter()
                .min_by_key(|(_, t)| **t)
                .map(|(s, _)| s.clone())
            {
                self.grants.remove(&oldest);
            }
        }
        self.grants.insert(session, Instant::now());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_session_isolation_expiry_and_rate_limits() {
        let mut gate = Gate::new("room", "film night").unwrap().unwrap();
        assert!(Gate::new("room", "").unwrap().is_none());
        assert!(Gate::new("room", &"密".repeat(129)).is_err());
        assert!(gate.admit("other", "session".into(), "film night").is_err());
        assert!(!gate.allows("session"));
        gate.admit("room", "session".into(), "film night").unwrap();
        assert!(gate.allows("session"));
        assert!(!gate.allows("other session"));
        gate.grants
            .insert("session".into(), Instant::now() - GRANT_TTL);
        assert!(!gate.allows("session"));
        for _ in 0..MAX_FAILURES {
            assert_eq!(
                gate.admit("room", "other".into(), "wrong").unwrap_err().0,
                StatusCode::LOCKED
            );
        }
        assert_eq!(
            gate.admit("room", "other".into(), "film night")
                .unwrap_err()
                .0,
            StatusCode::TOO_MANY_REQUESTS
        );
        gate.failures.get_mut("other").unwrap().0 = Instant::now() - WINDOW;
        gate.admit("room", "other".into(), "film night").unwrap();
        for i in 0..SESSION_LIMIT + 5 {
            gate.admit("room", i.to_string(), "film night").unwrap();
        }
        assert_eq!(gate.grants.len(), SESSION_LIMIT);
        for i in 0..SESSION_LIMIT {
            assert!(gate.admit("room", i.to_string(), "wrong").is_err());
        }
        assert_eq!(
            gate.admit("room", "extra".into(), "wrong").unwrap_err().0,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(gate.failures.len(), SESSION_LIMIT);
    }
}
