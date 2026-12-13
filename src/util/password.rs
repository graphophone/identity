pub async fn hash_password(password: &str) -> anyhow::Result<String> {
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let password_hash = bcrypt::hash_bytes(password, bcrypt::DEFAULT_COST)?;
        let password_hash = str::from_utf8(&password_hash)?;
        Ok(password_hash.to_string())
    })
    .await?
}

pub async fn verify_password(password: &str, password_hash: &str) -> anyhow::Result<bool> {
    let (password, password_hash) = (password.to_owned(), password_hash.to_owned());
    let is_valid =
        tokio::task::spawn_blocking(move || bcrypt::verify(password, &password_hash)).await??;
    Ok(is_valid)
}
