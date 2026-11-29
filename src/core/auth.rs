//! The single owner password and web UI sessions.

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use chrono::Duration;
use sha2::{Digest, Sha256};

use super::Core;

const SESSION_LIFETIME_DAYS: i64 = 30;
pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("a password has already been set")]
    AlreadySet,
    #[error("the password must be at least {MIN_PASSWORD_LEN} characters")]
    TooShort,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub enum PasswordCheck {
    Accepted,
    Rejected,
    /// Too many recent failures from this client.
    Throttled {
        retry_after: Duration,
    },
}

pub enum LogIn {
    Session(SessionToken),
    Rejected,
    Throttled { retry_after: Duration },
}

/// An opaque session token, handed to the browser as a cookie.
pub struct SessionToken(pub String);

impl Core {
    /// Whether first-run setup has been completed.
    pub async fn password_is_set(&self) -> anyhow::Result<bool> {
        Ok(self.password_hash().await?.is_some())
    }

    /// First-run only: set the owner password and open a session.
    pub async fn set_initial_password(&self, password: &str) -> Result<SessionToken, SetupError> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(SetupError::TooShort);
        }
        let hash = Argon2::default()
            .hash_password(password.as_bytes())
            .map_err(|e| anyhow::anyhow!("hashing password: {e}"))?
            .to_string();
        let inserted = sqlx::query(
            "INSERT INTO settings (key, value) VALUES ('password_hash', ?) ON CONFLICT DO NOTHING",
        )
        .bind(hash)
        .execute(&self.db)
        .await
        .map_err(anyhow::Error::from)?;
        if inserted.rows_affected() == 0 {
            return Err(SetupError::AlreadySet);
        }
        Ok(self.open_session().await?)
    }

    /// Open a session if `password` is the owner password and `client`
    /// is not throttled.
    pub async fn log_in(&self, client: &str, password: &str) -> anyhow::Result<LogIn> {
        Ok(match self.check_password(client, password).await? {
            PasswordCheck::Accepted => LogIn::Session(self.open_session().await?),
            PasswordCheck::Rejected => LogIn::Rejected,
            PasswordCheck::Throttled { retry_after } => LogIn::Throttled { retry_after },
        })
    }

    /// Check the owner password for `client` (a client IP or similar key):
    /// refused outright while the client is throttled after repeated
    /// failures; failures are counted and a success clears them.
    pub async fn check_password(
        &self,
        client: &str,
        password: &str,
    ) -> anyhow::Result<PasswordCheck> {
        let now = self.clock.now();
        if let Some(retry_after) = self.throttle.wait(client, now) {
            return Ok(PasswordCheck::Throttled { retry_after });
        }
        if self.password_matches(password).await? {
            self.throttle.succeeded(client);
            Ok(PasswordCheck::Accepted)
        } else {
            self.throttle.failed(client, now);
            Ok(PasswordCheck::Rejected)
        }
    }

    /// A recently verified password is remembered briefly so e-readers
    /// browsing page after page don't pay for argon2 on every request.
    async fn password_matches(&self, password: &str) -> anyhow::Result<bool> {
        let fingerprint: [u8; 32] = Sha256::digest(password.as_bytes()).into();
        let now = self.clock.now();
        if let Some((cached, until)) = *self.verified_password.lock().unwrap()
            && cached == fingerprint
            && now < until
        {
            return Ok(true);
        }
        let Some(stored) = self.password_hash().await? else {
            return Ok(false);
        };
        let parsed = PasswordHash::new(&stored).map_err(|e| anyhow::anyhow!("stored hash: {e}"))?;
        let ok = Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok();
        if ok {
            *self.verified_password.lock().unwrap() =
                Some((fingerprint, now + Duration::minutes(10)));
        }
        Ok(ok)
    }

    pub async fn session_is_valid(&self, token: &str) -> anyhow::Result<bool> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT token_hash FROM sessions WHERE token_hash = ? AND expires_at > ?",
        )
        .bind(hash_token(token))
        .bind(self.clock.now())
        .fetch_optional(&self.db)
        .await?;
        Ok(row.is_some())
    }

    pub async fn log_out(&self, token: &str) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(hash_token(token))
            .execute(&self.db)
            .await?;
        Ok(())
    }

    pub async fn purge_expired_sessions(&self) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(self.clock.now())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn open_session(&self) -> anyhow::Result<SessionToken> {
        let token = hex::encode(rand::random::<[u8; 32]>());
        let now = self.clock.now();
        sqlx::query("INSERT INTO sessions (token_hash, created_at, expires_at) VALUES (?, ?, ?)")
            .bind(hash_token(&token))
            .bind(now)
            .bind(now + Duration::days(SESSION_LIFETIME_DAYS))
            .execute(&self.db)
            .await?;
        Ok(SessionToken(token))
    }

    async fn password_hash(&self) -> anyhow::Result<Option<String>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT value FROM settings WHERE key = 'password_hash'")
                .fetch_optional(&self.db)
                .await?;
        Ok(row.map(|(v,)| v))
    }
}

pub fn session_lifetime() -> Duration {
    Duration::days(SESSION_LIFETIME_DAYS)
}

fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}
