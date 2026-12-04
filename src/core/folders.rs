//! Folders group Feeds; each Feed is in at most one.

use super::{ArticleList, Core, FeedSummary, Id, Page};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Folder {
    pub id: Id,
    pub name: String,
}

/// A Folder with its Feeds, for the Feed list.
pub struct FolderGroup {
    pub folder: Folder,
    pub unread: i64,
    pub feeds: Vec<FeedSummary>,
}

/// All Feeds, grouped by Folder (alphabetical), then the unfiled ones.
pub struct FeedTree {
    pub folders: Vec<FolderGroup>,
    pub unfiled: Vec<FeedSummary>,
}

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("A Folder named “{0}” already exists.")]
    Duplicate(String),
    #[error("A Folder needs a name.")]
    EmptyName,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for FolderError {
    fn from(e: sqlx::Error) -> Self {
        FolderError::Other(e.into())
    }
}

impl Core {
    pub async fn folders(&self) -> anyhow::Result<Vec<Folder>> {
        Ok(
            sqlx::query_as("SELECT id, name FROM folders ORDER BY name COLLATE NOCASE")
                .fetch_all(&self.db)
                .await?,
        )
    }

    pub async fn folder(&self, id: Id) -> anyhow::Result<Option<Folder>> {
        Ok(sqlx::query_as("SELECT id, name FROM folders WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db)
            .await?)
    }

    pub async fn create_folder(&self, name: &str) -> Result<Id, FolderError> {
        let name = valid_name(name)?;
        let result = sqlx::query_as::<_, (Id,)>(
            "INSERT INTO folders (name, created_at) VALUES (?, ?) RETURNING id",
        )
        .bind(&name)
        .bind(self.clock.now())
        .fetch_one(&self.db)
        .await;
        match result {
            Ok((id,)) => Ok(id),
            Err(e) if is_unique_violation(&e) => Err(FolderError::Duplicate(name)),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn rename_folder(&self, id: Id, name: &str) -> Result<(), FolderError> {
        let name = valid_name(name)?;
        match sqlx::query("UPDATE folders SET name = ? WHERE id = ?")
            .bind(&name)
            .bind(id)
            .execute(&self.db)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if is_unique_violation(&e) => Err(FolderError::Duplicate(name)),
            Err(e) => Err(e.into()),
        }
    }

    /// Delete a Folder; its Feeds become unfiled.
    pub async fn delete_folder(&self, id: Id) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM folders WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    pub async fn feed_tree(&self) -> anyhow::Result<FeedTree> {
        let mut feeds = self.feeds().await?;
        let mut folders = Vec::new();
        for folder in self.folders().await? {
            let (inside, rest): (Vec<_>, Vec<_>) = feeds
                .into_iter()
                .partition(|f| f.folder_id == Some(folder.id));
            feeds = rest;
            folders.push(FolderGroup {
                unread: inside.iter().map(|f| f.unread).sum(),
                feeds: inside,
                folder,
            });
        }
        Ok(FeedTree {
            folders,
            unfiled: feeds,
        })
    }

    pub async fn folder_unread_articles(
        &self,
        folder_id: Id,
        page: Page,
    ) -> anyhow::Result<ArticleList> {
        self.list_articles(
            "a.read_at IS NULL AND f.folder_id = ?",
            Some(folder_id),
            page,
        )
        .await
    }
}

fn valid_name(name: &str) -> Result<String, FolderError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        Err(FolderError::EmptyName)
    } else {
        Ok(name)
    }
}

pub(super) fn is_unique_violation(e: &sqlx::Error) -> bool {
    e.as_database_error()
        .is_some_and(|d| d.is_unique_violation())
}
