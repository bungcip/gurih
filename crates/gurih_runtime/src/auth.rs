use crate::context::RuntimeContext;
use crate::datastore::DataStore;
use hmac::Hmac;
use pbkdf2::pbkdf2;
use serde_json::Value;
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

struct Session {
    ctx: RuntimeContext,
    expires_at: Instant,
}

pub struct AuthEngine {
    datastore: Arc<dyn DataStore>,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    // Track failed attempts: Username -> (Count, Timestamp of first failure in window)
    login_attempts: Arc<Mutex<HashMap<String, (u32, Instant)>>>,
    user_table: String,
    dummy_hash: String,
    schema: Option<Arc<gurih_ir::Schema>>,
}

// Sentinel: Limits for preventing memory exhaustion
const MAX_LOGIN_ATTEMPTS: usize = 1000;
const MAX_SESSIONS: usize = 10000;

pub fn hash_password(password: &str) -> String {
    // Generate a random salt
    let salt = Uuid::new_v4().to_string();
    // V4 uses 600,000 iterations (OWASP recommendation for PBKDF2-HMAC-SHA256)
    let iterations = 600_000;

    let mut hash = [0u8; 32];
    pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt.as_bytes(), iterations, &mut hash).expect("HMAC error");

    let hash_hex = hex::encode(hash);

    // Format: v4$iterations$salt$hash
    format!("v4${}${}${}", iterations, salt, hash_hex)
}

fn verify_password(password: &str, stored_value: &str) -> bool {
    let mut valid_format = false;
    let mut salt = "dummy_salt";
    let mut stored_hash_str = "";
    // Default iterations for verification flow (to prevent timing attacks by always running PBKDF2)
    // We default to v4 cost (600k) if format is invalid, to match dummy_hash cost.
    let mut iterations = 600_000;

    // Parse stored value
    if stored_value.starts_with("v4$") {
        let parts: Vec<&str> = stored_value.split('$').collect();
        if parts.len() == 4
            && let Ok(iter) = parts[1].parse::<u32>()
        {
            iterations = iter;
            salt = parts[2];
            stored_hash_str = parts[3];
            valid_format = true;
        }
    } else if stored_value.starts_with("v3$") {
        // Backward compatibility for v3 (100k iterations, fixed format)
        let parts: Vec<&str> = stored_value.split('$').collect();
        if parts.len() == 3 {
            iterations = 100_000;
            salt = parts[1];
            stored_hash_str = parts[2];
            valid_format = true;
        }
    }

    // Always perform PBKDF2 to prevent timing attacks
    // If format is invalid, we calculate hash with dummy salt (using default 600k cost) and discard result
    let mut computed = [0u8; 32];
    pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt.as_bytes(), iterations, &mut computed).expect("HMAC error");

    if !valid_format {
        return false;
    }

    let mut stored_hash_bytes = [0u8; 32];
    if hex::decode_to_slice(stored_hash_str, &mut stored_hash_bytes).is_err() {
        return false;
    }

    // Constant-time comparison
    computed.ct_eq(&stored_hash_bytes).into()
}

impl AuthEngine {
    pub fn new(
        datastore: Arc<dyn DataStore>,
        user_table: Option<String>,
        schema: Option<Arc<gurih_ir::Schema>>,
    ) -> Self {
        // Use a random password for dummy hash so it matches nothing known
        // This will now use v4 format (600k iterations)
        let dummy_hash = hash_password(&Uuid::new_v4().to_string());
        Self {
            datastore,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            login_attempts: Arc::new(Mutex::new(HashMap::new())),
            user_table: user_table.unwrap_or_else(|| "user".to_string()),
            dummy_hash,
            schema,
        }
    }

    #[allow(clippy::collapsible_if)]
    pub async fn login(&self, username: &str, password: &str) -> Result<RuntimeContext, String> {
        self.cleanup_login_attempts();
        self.cleanup_sessions();

        // Rate Limiting Check
        {
            let mut attempts = self.login_attempts.lock().unwrap();
            // Copy values to avoid borrow conflict
            if let Some((count, last_time)) = attempts.get(username).copied() {
                if count >= 5 {
                    if last_time.elapsed() < Duration::from_secs(300) {
                        // Sentinel: NEVER perform expensive dummy hash calculations during rate limit rejections,
                        // as this converts an auth bypass attempt into a CPU exhaustion DoS vulnerability.
                        // Rate limit rejections do not need timing attack mitigation because the response time
                        // applies equally to both valid and invalid locked-out usernames.
                        return Err("Too many failed attempts. Please try again later.".to_string());
                    }
                    attempts.remove(username);
                }
            }
        }

        let mut user_opt = None;
        if username.len() <= 255 {
            let mut filters = HashMap::new();
            filters.insert("username".to_string(), username.to_string());
            user_opt = self.datastore.find_first(&self.user_table, filters).await?;
        }

        // Determine if login is successful
        let mut stored_password_owned = self.dummy_hash.clone();
        let mut user_ref: Option<Arc<Value>> = None;

        if let Some(user_arc) = user_opt {
            if let Some(pwd) = user_arc.get("password").and_then(|v| v.as_str()) {
                stored_password_owned = pwd.to_string();
            }
            user_ref = Some(user_arc);
        }

        // Sentinel: Prevent CPU exhaustion DoS from excessively long inputs to PBKDF2
        // We do this check here so that invalid attempts are still tracked against rate limits
        let is_input_too_long = username.len() > 255 || password.len() > 1024;

        // If input is too long, we don't verify the real password to prevent CPU exhaustion.
        // We also want to avoid timing attacks, so we run a dummy hash.
        let password_valid = if is_input_too_long {
            verify_password("dummy", &self.dummy_hash);
            false
        } else {
            // Always verify password to prevent timing attacks
            verify_password(password, &stored_password_owned)
        };

        if user_ref.is_none() || !password_valid || is_input_too_long {
            if username.len() <= 255 {
                let mut attempts = self.login_attempts.lock().unwrap();
                let entry = attempts.entry(username.to_string()).or_insert((0, Instant::now()));

                if entry.1.elapsed() > Duration::from_secs(300) {
                    // Window expired, reset
                    entry.0 = 1;
                    entry.1 = Instant::now();
                } else {
                    entry.0 += 1;
                }
            }

            return Err("Invalid username or password".to_string());
        }

        // Success - Clear attempts
        {
            let mut attempts = self.login_attempts.lock().unwrap();
            attempts.remove(username);
        }

        let user = user_ref.unwrap();
        let user_id = user.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_string();

        let role = user.get("role").and_then(|v| v.as_str()).unwrap_or("user").to_string();

        // Map role to permissions
        let mut permissions = if role == "admin" || role == "HRManager" {
            vec!["*".to_string()]
        } else {
            vec![]
        };

        // Sentinel: Load permissions from schema
        if let Some(schema) = &self.schema {
            if let Some(perm_schema) = schema.permissions.get(&gurih_ir::Symbol::from(role.as_str())) {
                permissions.extend(perm_schema.rules.clone());
            }
        }

        let token = Uuid::new_v4().to_string();
        let ctx = RuntimeContext {
            user_id,
            roles: vec![role],
            permissions,
            token: Some(token.clone()),
        };

        // Store session
        self.sessions.lock().unwrap().insert(
            token,
            Session {
                ctx: ctx.clone(),
                expires_at: Instant::now() + Duration::from_secs(86400), // 24 hours
            },
        );

        Ok(ctx)
    }

    pub fn verify_token(&self, token: &str) -> Option<RuntimeContext> {
        if token.len() > 128 {
            return None;
        }
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(session) = sessions.get(token) {
            if Instant::now() > session.expires_at {
                sessions.remove(token);
                return None;
            }
            return Some(session.ctx.clone());
        }
        None
    }

    pub fn logout(&self, token: &str) {
        if token.len() > 128 {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap();
        sessions.remove(token);
    }

    #[cfg(test)]
    pub fn expire_session(&self, token: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(session) = sessions.get_mut(token) {
            session.expires_at = Instant::now() - Duration::from_secs(1);
        }
    }

    fn cleanup_login_attempts(&self) {
        let mut attempts = self.login_attempts.lock().unwrap();
        if attempts.len() >= MAX_LOGIN_ATTEMPTS {
            // Remove expired entries first
            attempts.retain(|_, (_, time)| time.elapsed() < Duration::from_secs(300));

            // Sentinel: If still over limit, use priority eviction.
            // We prioritize removing lowest counts (noise) first, then oldest entries.
            // This prevents bypassing rate limits by flooding with count=1 entries.
            if attempts.len() >= MAX_LOGIN_ATTEMPTS {
                // Collect keys, counts, and times
                let mut entries: Vec<(String, u32, Instant)> =
                    attempts.iter().map(|(k, (c, t))| (k.clone(), *c, *t)).collect();

                // Sort Priority:
                // 1. Count (Ascending) -> Remove lowest counts first (noise)
                // 2. Time (Ascending) -> Remove oldest timestamp first
                entries.sort_by(|a, b| match a.1.cmp(&b.1) {
                    std::cmp::Ordering::Equal => a.2.cmp(&b.2),
                    other => other,
                });

                // Remove bottom 10% (lowest priority to keep = highest priority to remove)
                let target_size = (MAX_LOGIN_ATTEMPTS * 9) / 10;
                let remove_count = attempts.len().saturating_sub(target_size).max(1);

                // Select entries to evict. Prioritize count < 5, but if we haven't found enough,
                // fall back to evicting anything to ensure we respect MAX_LOGIN_ATTEMPTS.
                let mut keys_to_remove: Vec<String> = entries
                    .iter()
                    .filter(|(_, c, _)| *c < 5)
                    .take(remove_count)
                    .map(|(k, _, _)| k.clone())
                    .collect();

                // If filtering by c < 5 didn't yield enough, forcefully take remaining from oldest
                if keys_to_remove.len() < remove_count {
                    let missing = remove_count - keys_to_remove.len();
                    let extra_keys: Vec<String> = entries
                        .iter()
                        .filter(|(k, _, _)| !keys_to_remove.contains(k))
                        .take(missing)
                        .map(|(k, _, _)| k.clone())
                        .collect();
                    keys_to_remove.extend(extra_keys);
                }

                for k in keys_to_remove {
                    attempts.remove(&k);
                }
            }
        }
    }

    fn cleanup_sessions(&self) {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.len() >= MAX_SESSIONS {
            // Remove expired sessions
            sessions.retain(|_, session| Instant::now() < session.expires_at);

            // Sentinel: If still over limit, remove oldest sessions to prevent OOM
            if sessions.len() >= MAX_SESSIONS {
                // Remove ~10% with closest expiration to make space
                let target_size = (MAX_SESSIONS * 9) / 10;
                let remove_count = sessions.len().saturating_sub(target_size).max(1);

                let mut entries: Vec<(String, Instant)> =
                    sessions.iter().map(|(k, s)| (k.clone(), s.expires_at)).collect();

                entries.sort_by(|a, b| a.1.cmp(&b.1));

                let keys_to_remove: Vec<String> = entries.into_iter().take(remove_count).map(|(k, _)| k).collect();

                for k in keys_to_remove {
                    sessions.remove(&k);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryDataStore;
    use serde_json::json;

    #[tokio::test]
    async fn test_login_timing_mitigation_logic() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store.clone(), None, None);

        // 1. Test non-existent user
        let result = auth.login("nonexistent", "password").await;
        assert_eq!(result.err().unwrap(), "Invalid username or password");

        // 2. Test existing user with wrong password
        let hashed = hash_password("correct_password");
        store
            .insert(
                "user",
                json!({
                    "username": "existing",
                    "password": hashed,
                    "role": "user"
                }),
            )
            .await
            .unwrap();

        let result = auth.login("existing", "wrong_password").await;
        assert_eq!(result.err().unwrap(), "Invalid username or password");

        // 3. Test existing user with correct password
        let result = auth.login("existing", "correct_password").await;
        assert!(result.is_ok());
    }

    #[test]
    fn test_v4_hashing() {
        let password = "new_secure_password";
        let stored = hash_password(password);
        assert!(stored.starts_with("v4$"));
        // Ensure iteration count is present
        assert!(stored.contains("$600000$"));

        assert!(verify_password(password, &stored));
        assert!(!verify_password("wrong", &stored));
    }

    #[test]
    fn test_v3_backward_compatibility() {
        // Manually create a v3 hash (100k iterations)
        let password = "legacy_password";
        let salt = "somesalt";
        let iterations = 100_000;
        let mut hash = [0u8; 32];
        pbkdf2::<Hmac<Sha256>>(password.as_bytes(), salt.as_bytes(), iterations, &mut hash).expect("HMAC error");
        let hash_hex = hex::encode(hash);
        let v3_hash = format!("v3${}${}", salt, hash_hex);

        assert!(verify_password(password, &v3_hash));
        assert!(!verify_password("wrong", &v3_hash));
    }

    #[tokio::test]
    async fn test_session_expiration() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store.clone(), None, None);

        let hashed = hash_password("secret");
        store
            .insert(
                "user",
                json!({
                    "username": "user1",
                    "password": hashed,
                    "role": "user"
                }),
            )
            .await
            .unwrap();

        // 1. Login
        let ctx = auth.login("user1", "secret").await.unwrap();
        let token = ctx.token.unwrap();

        // 2. Verify Valid
        assert!(auth.verify_token(&token).is_some());

        // 3. Expire Session
        auth.expire_session(&token);

        // 4. Verify Invalid
        assert!(auth.verify_token(&token).is_none());
    }

    #[tokio::test]
    async fn test_login_attempts_memory_exhaustion() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store.clone(), None, None);

        // Manually fill attempts to limit + 50
        {
            let mut attempts = auth.login_attempts.lock().unwrap();
            for i in 0..(MAX_LOGIN_ATTEMPTS + 50) {
                let username = format!("user_{}", i);
                attempts.insert(username, (1, Instant::now()));
            }
        }

        // Trigger login which should cleanup
        let _ = auth.login("another_user", "wrong_password").await;

        let attempts = auth.login_attempts.lock().unwrap();
        // Should be cleared because all are "recent", so retain keeps them,
        // but then size > MAX so it triggers eviction (removes 10%).
        // 1050 - 100 = 950. Then "another_user" is inserted -> 951.
        assert!(attempts.len() <= MAX_LOGIN_ATTEMPTS);
        // We assert it's bounded, and roughly what we expect from eviction policy
        assert!(attempts.len() > 900);
    }

    #[test]
    fn test_cleanup_login_attempts_priority() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store, None, None);

        // Populate with MAX entries
        // 1. One "banned" user (count=5)
        // 2. 999 "innocent" users (count=1)
        {
            let mut attempts = auth.login_attempts.lock().unwrap();

            // Insert banned user (oldest)
            attempts.insert("banned_user".to_string(), (5, Instant::now() - Duration::from_secs(10)));

            // Insert innocent users
            for i in 0..(MAX_LOGIN_ATTEMPTS - 1) {
                attempts.insert(format!("user_{}", i), (1, Instant::now()));
            }
        }

        auth.cleanup_login_attempts();

        let attempts = auth.login_attempts.lock().unwrap();

        // Expectation: Low count users (count=1) are removed first.
        // Banned user (count=5) should be retained because it has higher priority to keep.
        assert!(attempts.contains_key("banned_user"), "Banned user should be retained");
        assert!(attempts.len() < MAX_LOGIN_ATTEMPTS, "Size should be reduced");

        // We remove 10% (100). So size should be 900.
        // Initial: 1000. Removed: 100.
        assert_eq!(attempts.len(), 900);
    }

    #[test]
    fn test_cleanup_login_attempts_overflow_banned() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store, None, None);

        // Populate with MAX + 50 entries, all banned
        {
            let mut attempts = auth.login_attempts.lock().unwrap();
            for i in 0..(MAX_LOGIN_ATTEMPTS + 50) {
                // Vary time slightly to ensure deterministic sort
                let time = Instant::now() + Duration::from_millis(i as u64);
                attempts.insert(format!("banned_{}", i), (5, time));
            }
        }

        auth.cleanup_login_attempts();

        let attempts = auth.login_attempts.lock().unwrap();

        // Should remove oldest 10% (100)
        // Initial: 1050
        // Removed: 100
        // Result: 950
        // Verify it didn't clear everything
        assert!(!attempts.is_empty(), "Should not clear all banned users");
        assert!(attempts.len() < MAX_LOGIN_ATTEMPTS + 50, "Should reduce size");
        // Verify rough size (approx 950)
        assert!(
            attempts.len() >= 900 && attempts.len() <= 1000,
            "Should remove approx 10%"
        );
    }

    #[test]
    fn test_rate_limit_bypass_eviction() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store, None, None);

        // Populate with:
        // 1. Target user (count=4) - High priority to keep
        // 2. MAX users (count=1) - Noise
        {
            let mut attempts = auth.login_attempts.lock().unwrap();

            // Insert target
            attempts.insert("target_user".to_string(), (4, Instant::now()));

            // Insert noise
            for i in 0..(MAX_LOGIN_ATTEMPTS) {
                attempts.insert(format!("noise_{}", i), (1, Instant::now()));
            }
        }

        // Trigger cleanup
        auth.cleanup_login_attempts();

        let attempts = auth.login_attempts.lock().unwrap();

        // Vulnerability Check:
        // Current implementation removes ALL count < 5.
        // So target_user (count=4) is evicted.
        // We assert valid behavior (it SHOULD be there), so this test SHOULD FAIL before fix.
        assert!(
            attempts.contains_key("target_user"),
            "Target user (count=4) should be preserved over noise (count=1)"
        );
    }
    #[tokio::test]
    async fn test_login_long_password_rate_limit() {
        let store = Arc::new(MemoryDataStore::new());
        let auth = AuthEngine::new(store.clone(), None, None);
        let long_pw = "a".repeat(1025);

        {
            let mut attempts = auth.login_attempts.lock().unwrap();
            attempts.insert("testuser".to_string(), (5, Instant::now()));
        }

        // Attempt should be rate limited
        let res = auth.login("testuser", &long_pw).await;
        assert_eq!(res.err().unwrap(), "Too many failed attempts. Please try again later.");
    }
}
