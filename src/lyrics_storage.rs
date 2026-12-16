//! PostgreSQL lyrics and private drafts. Writes stay behind backend authorization.
use axum::http::StatusCode;
use serde::Deserialize;
use sqlx::PgPool;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Lyrics storage is not configured. Set backend DATABASE_URL and restart.")]
    NotConfigured,
    #[error("PostgreSQL storage operation failed; check backend database logs.")]
    Database,
    #[error("Stored lyrics are missing or invalid. Re-upload through the dashboard.")]
    InvalidFile,
    #[error("draft not found")]
    DraftMissing,
    #[error("{0}")]
    InvalidContent(&'static str),
}
impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        eprintln!("lyrics database operation failed: {error}");
        Self::Database
    }
}
impl Error {
    pub fn details(&self) -> (StatusCode, &'static str) {
        match self {
            Self::Database => (StatusCode::INTERNAL_SERVER_ERROR, "database_unavailable"),
            Self::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "storage_not_configured"),
            Self::InvalidFile => (StatusCode::INTERNAL_SERVER_ERROR, "lyrics_invalid"),
            Self::DraftMissing => (StatusCode::NOT_FOUND, "draft_not_found"),
            Self::InvalidContent(_) => (StatusCode::BAD_REQUEST, "invalid_lyrics"),
        }
    }
}

pub struct Storage {
    database: PgPool,
}
#[derive(sqlx::FromRow)]
pub struct Record {
    pub id: String,
    pub track_id: String,
    pub filename: String,
}
#[derive(serde::Serialize, Deserialize, sqlx::FromRow)]
pub struct Draft {
    pub id: String,
    pub track_id: String,
    pub filename: String,
    pub text: String,
}

impl Storage {
    pub fn new(database: PgPool) -> Self {
        Self { database }
    }
    pub async fn find(&self, id: &str) -> Result<Option<Record>, Error> {
        Ok(
            sqlx::query_as("SELECT id,track_id,filename FROM published_lyrics WHERE track_id=$1")
                .bind(id)
                .fetch_optional(&self.database)
                .await?,
        )
    }
    pub async fn list(&self) -> Result<Vec<Record>, Error> {
        // ponytail: first 1000 uploads; add dashboard pagination beyond this ceiling.
        Ok(sqlx::query_as(
            "SELECT id,track_id,filename FROM published_lyrics ORDER BY track_id LIMIT 1000",
        )
        .fetch_all(&self.database)
        .await?)
    }
    pub async fn text(&self, record: &Record) -> Result<String, Error> {
        sqlx::query_scalar("SELECT text FROM published_lyrics WHERE id=$1 AND track_id=$2")
            .bind(&record.id)
            .bind(&record.track_id)
            .fetch_optional(&self.database)
            .await?
            .ok_or(Error::InvalidFile)
    }
    pub async fn save(&self, id: &str, filename: &str, text: &str) -> Result<(), Error> {
        sqlx::query("INSERT INTO published_lyrics(id,track_id,filename,text) VALUES($1,$2,$3,$4) ON CONFLICT(track_id) DO UPDATE SET filename=EXCLUDED.filename,text=EXCLUDED.text")
            .bind(super::postgres::random_id().map_err(|_| Error::Database)?)
            .bind(id).bind(filename).bind(text).execute(&self.database).await?;
        Ok(())
    }
    pub async fn drafts(&self) -> Result<Vec<Draft>, Error> {
        Ok(sqlx::query_as("SELECT id,track_id,filename,''::text AS text FROM lyrics_drafts ORDER BY track_id LIMIT 1000")
            .fetch_all(&self.database).await?)
    }
    pub async fn draft(&self, id: &str) -> Result<Option<Draft>, Error> {
        Ok(
            sqlx::query_as("SELECT id,track_id,filename,text FROM lyrics_drafts WHERE track_id=$1")
                .bind(id)
                .fetch_optional(&self.database)
                .await?,
        )
    }
    pub async fn save_draft(&self, id: &str, filename: &str, text: &str) -> Result<(), Error> {
        sqlx::query("INSERT INTO lyrics_drafts(id,track_id,filename,text) VALUES($1,$2,$3,$4) ON CONFLICT(track_id) DO UPDATE SET filename=EXCLUDED.filename,text=EXCLUDED.text")
            .bind(super::postgres::random_id().map_err(|_| Error::Database)?)
            .bind(id).bind(filename).bind(text).execute(&self.database).await?;
        Ok(())
    }
    /// Lock the draft through publish/delete so replicas cannot lose a concurrent edit.
    pub async fn publish(&self, id: &str) -> Result<(), Error> {
        let mut tx = self.database.begin().await?;
        let draft: Draft = sqlx::query_as(
            "SELECT id,track_id,filename,text FROM lyrics_drafts WHERE track_id=$1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::DraftMissing)?;
        super::admin::parse(&draft.filename, &draft.text).map_err(Error::InvalidContent)?;
        sqlx::query("INSERT INTO published_lyrics(id,track_id,filename,text) VALUES($1,$2,$3,$4) ON CONFLICT(track_id) DO UPDATE SET filename=EXCLUDED.filename,text=EXCLUDED.text")
            .bind(super::postgres::random_id().map_err(|_| Error::Database)?)
            .bind(id).bind(&draft.filename).bind(&draft.text).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM lyrics_drafts WHERE track_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn delete_draft(&self, id: &str) -> Result<(), Error> {
        sqlx::query("DELETE FROM lyrics_drafts WHERE track_id=$1")
            .bind(id)
            .execute(&self.database)
            .await?;
        Ok(())
    }
    pub async fn delete(&self, id: &str) -> Result<(), Error> {
        sqlx::query("DELETE FROM published_lyrics WHERE track_id=$1")
            .bind(id)
            .execute(&self.database)
            .await?;
        Ok(())
    }
}
