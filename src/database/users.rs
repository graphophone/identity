use sqlx::Result;

use crate::{
    database::{IdentityDb, admins::AdminsDb},
    util,
};

pub trait UsersDb {
    async fn get_basic_users(&self, user_ids: &[i64]) -> Result<Vec<BasicUserData>>;
    async fn get_basic_user(&self, user_id: i64) -> Result<BasicUserData>;
    async fn get_full_user(&self, user_id: i64, with_email: bool) -> Result<FullUserData>;
    async fn create_user(&self, data: &CreateUserData) -> anyhow::Result<i64>;
    async fn get_user_assets(&self, user_id: i64) -> Result<Option<UserAssetsData>>;
    async fn delete_user(&self, user_id: i64) -> Result<()>;
    async fn update_user(&self, user_id: i64, data: &UpdateUserData) -> Result<()>;
    async fn update_avatar(&self, user_id: i64, id: Option<&str>) -> Result<Option<String>>;
    async fn update_banner(&self, user_id: i64, id: Option<&str>) -> Result<Option<String>>;
    async fn update_password(
        &self,
        user_id: i64,
        old_password: &str,
        new_password: &str,
    ) -> sqlx::Result<()>;
    async fn verify_password(&self, login: &str, password: &str) -> anyhow::Result<i64>;
    async fn search_users(
        &self,
        search_token: &str,
        limit: i64,
        last_id: Option<i64>,
    ) -> Result<Vec<UserSearchData>>;
}

impl UsersDb for IdentityDb {
    async fn create_user(&self, data: &CreateUserData) -> anyhow::Result<i64> {
        let password_hash = util::password::hash_password(&data.password).await?;

        let mut tx = self.pool.begin().await?;
        Self::check_email_available_with_transaction(&mut *tx, &data.email).await?;

        let id = sqlx::query_scalar!(
            r"
            INSERT INTO users (
                username,
                email,
                password_hash,
                first_name,
                last_name
            )
            VALUES ($1, LOWER($2), $3, $4, $5)
            RETURNING id;",
            data.username,
            data.email,
            password_hash,
            data.first_name,
            data.last_name,
        )
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(id)
    }

    async fn get_user_assets(&self, user_id: i64) -> Result<Option<UserAssetsData>> {
        sqlx::query_as!(
            UserAssetsData,
            r"
            SELECT avatar_id, banner_id
            FROM users
            WHERE id = $1;",
            user_id
        )
        .fetch_optional(&self.pool)
        .await
    }

    async fn delete_user(&self, user_id: i64) -> Result<()> {
        sqlx::query!(
            r"
            DELETE FROM users WHERE id = $1;",
            user_id
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn update_password(
        &self,
        user_id: i64,
        old_password: &str,
        new_password: &str,
    ) -> sqlx::Result<()> {
        let mut tx = self.pool.begin().await?;

        let password_hash = sqlx::query_scalar!(
            r"
            SELECT password_hash
            FROM users
            WHERE id = $1;",
            user_id
        )
        .fetch_one(&mut *tx)
        .await?;

        let is_valid = util::password::verify_password(old_password, &password_hash)
            .await
            .map_err(|_| sqlx::Error::InvalidArgument("invalid hash".to_string()))?;
        if !is_valid {
            return Err(sqlx::Error::InvalidArgument("invalid hash".to_string()));
        }

        let password_hash = util::password::hash_password(new_password)
            .await
            .map_err(|_| sqlx::Error::WorkerCrashed)?;
        sqlx::query!(
            r"
            UPDATE users
            SET password_hash = $2
            WHERE id = $1",
            user_id,
            password_hash
        )
        .execute(tx.as_mut())
        .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn update_avatar(&self, user_id: i64, id: Option<&str>) -> Result<Option<String>> {
        let old_url: Option<String> = sqlx::query_scalar!(
            r"
            UPDATE users
            SET avatar_id = $2
            WHERE id = $1
            RETURNING OLD.avatar_id;",
            user_id,
            id
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(old_url)
    }

    async fn update_banner(&self, user_id: i64, id: Option<&str>) -> Result<Option<String>> {
        let old_url: Option<String> = sqlx::query_scalar!(
            r"
            UPDATE users
            SET banner_id = $2
            WHERE id = $1
            RETURNING OLD.banner_id;",
            user_id,
            id
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(old_url)
    }

    async fn get_basic_users(&self, user_ids: &[i64]) -> Result<Vec<BasicUserData>> {
        let users: Vec<BasicUserData> = sqlx::query_as!(
            BasicUserData,
            r"
            SELECT
                id user_id,
                username,
                avatar_id
            FROM users
            WHERE id IN (SELECT * FROM UNNEST($1::bigint[]));",
            user_ids
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(users)
    }

    async fn get_full_user(&self, user_id: i64, with_email: bool) -> Result<FullUserData> {
        let user = sqlx::query_as!(
            FullUserData,
            r"
            SELECT
                id user_id,
                username,
                CASE
                    WHEN $2 THEN email
                    ELSE NULL
                END email,
                avatar_id,
                banner_id,
                first_name,
                last_name,
                bio,
                country,
                city,
                date_part('epoch', created_at)::numeric::bigint created_at
            FROM users
            WHERE id = $1;",
            user_id,
            with_email
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(user)
    }

    async fn get_basic_user(&self, user_id: i64) -> Result<BasicUserData> {
        let user = sqlx::query_as!(
            BasicUserData,
            r"
            SELECT
                id user_id,
                username,
                avatar_id
            FROM users
            WHERE id = $1;",
            user_id
        )
        .fetch_one(&self.pool)
        .await?;

        Ok(user)
    }

    async fn update_user(&self, user_id: i64, data: &UpdateUserData) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::check_email_available_with_transaction(&mut *tx, &data.email).await?;

        sqlx::query!(
            r"
            UPDATE users
            SET 
                username = $2,
                first_name = $3,
                last_name = $4,
                bio = $5,
                email = LOWER($6),
                country = $7,
                city = $8
            WHERE id = $1",
            user_id,
            data.username,
            data.first_name,
            data.last_name,
            data.bio,
            data.email,
            data.country,
            data.city,
        )
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    async fn verify_password(&self, login: &str, password: &str) -> anyhow::Result<i64> {
        let res = sqlx::query!(
            r"
            SELECT id, password_hash
            FROM users
            WHERE username = $1 OR email = LOWER($1);",
            login
        )
        .fetch_one(&self.pool)
        .await
        .map_err(anyhow::Error::from)?;

        let (id, password_hash) = (res.id, res.password_hash);
        let is_valid = util::password::verify_password(password, &password_hash).await?;
        if !is_valid {
            anyhow::bail!("invalid password");
        }

        Ok(id)
    }

    async fn search_users(
        &self,
        search_token: &str,
        limit: i64,
        last_id: Option<i64>,
    ) -> Result<Vec<UserSearchData>> {
        let records = sqlx::query!(
            r#"
            WITH ranked AS (
                SELECT
                    U.id,
                    ROW_NUMBER() OVER (
                        ORDER BY
                            word_similarity($1, U.username) DESC,
                            similarity($1, U.username) DESC,
                            U.id DESC
                    ) ranking_id
                FROM users U
                WHERE $1 <% U.username
            ), page AS (
                SELECT R.id, R.ranking_id
                FROM ranked R
                WHERE R.ranking_id > $3
                ORDER BY R.ranking_id
                LIMIT $2
            )
            SELECT
                P.ranking_id "ranking_id!",
                U.id user_id,
                U.username,
                U.avatar_id
            FROM page P
            JOIN users U
            ON U.id = P.id
            ORDER BY P.ranking_id;"#,
            search_token,
            limit,
            last_id.unwrap_or(i64::MIN),
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(records
            .into_iter()
            .map(|record| UserSearchData {
                ranking_id: record.ranking_id,
                user: BasicUserData {
                    user_id: record.user_id,
                    username: record.username,
                    avatar_id: record.avatar_id,
                },
            })
            .collect())
    }
}

pub struct BasicUserData {
    pub user_id: i64,
    pub username: String,
    pub avatar_id: Option<String>,
}

pub struct FullUserData {
    pub user_id: i64,
    pub username: String,
    pub email: Option<String>,
    pub avatar_id: Option<String>,
    pub banner_id: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub bio: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub created_at: Option<i64>,
}

pub struct UserAssetsData {
    pub avatar_id: Option<String>,
    pub banner_id: Option<String>,
}

pub struct UpdateUserData {
    pub username: String,
    pub email: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub bio: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
}

pub struct CreateUserData {
    pub username: String,
    pub email: String,
    pub password: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
}

pub struct UserSearchData {
    pub ranking_id: i64,
    pub user: BasicUserData,
}
