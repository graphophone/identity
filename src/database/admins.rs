use sqlx::{PgConnection, Result};

use crate::{database::IdentityDb, util};

pub trait AdminsDb {
    async fn get_removed_admins(&self, admins: &[AdminData]) -> Result<Vec<String>>;
    async fn sync_admins(&self, admins: &[AdminData]) -> anyhow::Result<()>;
    async fn check_email_available_with_transaction(
        tx: &mut PgConnection,
        email: &str,
    ) -> Result<()>;
    async fn verify_admin_password(&self, email: &str, password: &str) -> anyhow::Result<String>;
}

impl AdminsDb for IdentityDb {
    async fn get_removed_admins(&self, admins: &[AdminData]) -> Result<Vec<String>> {
        let emails: Vec<String> = admins.iter().map(|v| v.email.to_lowercase()).collect();

        sqlx::query_scalar!(
            r"
            SELECT email
            FROM admins
            WHERE email NOT IN (SELECT * FROM UNNEST($1::text[]));",
            &emails
        )
        .fetch_all(&self.pool)
        .await
    }

    async fn sync_admins(&self, admins: &[AdminData]) -> anyhow::Result<()> {
        let mut emails = Vec::new();
        let mut password_hashes = Vec::new();
        for admin in admins {
            emails.push(admin.email.to_lowercase());
            password_hashes.push(util::password::hash_password(&admin.password).await?);
        }

        let mut tx = self.pool.begin().await?;

        let taken_emails = sqlx::query_scalar!(
            r"
            SELECT email
            FROM users
            WHERE email IN (SELECT * FROM UNNEST($1::text[]));",
            &emails
        )
        .fetch_all(&mut *tx)
        .await?;
        if !taken_emails.is_empty() {
            anyhow::bail!(
                "admin emails already belong to users: {}",
                taken_emails.join(", ")
            );
        }

        sqlx::query!(
            r"
            DELETE FROM admins
            WHERE email NOT IN (SELECT * FROM UNNEST($1::text[]));",
            &emails
        )
        .execute(&mut *tx)
        .await?;

        sqlx::query!(
            r"
            INSERT INTO admins (email, password_hash)
            SELECT * FROM UNNEST($1::text[], $2::text[])
            ON CONFLICT (email) DO UPDATE
            SET password_hash = EXCLUDED.password_hash;",
            &emails,
            &password_hashes
        )
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn check_email_available_with_transaction(
        tx: &mut PgConnection,
        email: &str,
    ) -> Result<()> {
        let is_taken = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM admins
                WHERE email = LOWER($1)
            ) "is_taken!";"#,
            email
        )
        .fetch_one(tx)
        .await?;

        if is_taken {
            return Err(sqlx::Error::InvalidArgument(
                "email already taken".to_string(),
            ));
        }

        Ok(())
    }

    async fn verify_admin_password(&self, email: &str, password: &str) -> anyhow::Result<String> {
        let res = sqlx::query!(
            r"
            SELECT email, password_hash
            FROM admins
            WHERE email = LOWER($1);",
            email
        )
        .fetch_one(&self.pool)
        .await?;

        let is_valid = util::password::verify_password(password, &res.password_hash).await?;
        if !is_valid {
            anyhow::bail!("invalid password");
        }

        Ok(res.email)
    }
}

pub struct AdminData {
    pub email: String,
    pub password: String,
}
