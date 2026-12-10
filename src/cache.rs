use std::collections::HashSet;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CachedMetadata {
    pub artist: Option<String>,
    pub title: String,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub compilation: bool,
    pub disc_number: Option<u32>,
    pub track_number: Option<u32>,
    pub duration: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStamp {
    size: u64,
    modified_ns: i128,
    device: u64,
    inode: u64,
}

impl FileStamp {
    pub fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified_ns: i128::from(metadata.mtime()) * 1_000_000_000
                + i128::from(metadata.mtime_nsec()),
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

pub struct MetadataCache {
    connection: Connection,
    root: String,
    seen: HashSet<String>,
}

impl MetadataCache {
    pub fn open(path: &Path, root: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let connection = Connection::open(path).map_err(|error| error.to_string())?;
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE IF NOT EXISTS tracks (
                   root TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL,
                   modified_ns TEXT NOT NULL, device INTEGER NOT NULL, inode INTEGER NOT NULL,
                   artist TEXT, title TEXT NOT NULL, album TEXT, album_artist TEXT,
                   compilation INTEGER NOT NULL, disc_number INTEGER, track_number INTEGER,
                   duration_ms INTEGER, PRIMARY KEY(root, path));
                 CREATE INDEX IF NOT EXISTS tracks_identity ON tracks(root, device, inode);
                 CREATE TABLE IF NOT EXISTS aliases (
                   root TEXT NOT NULL, old_path TEXT NOT NULL, new_path TEXT NOT NULL,
                   PRIMARY KEY(root, old_path));",
            )
            .map_err(|error| error.to_string())?;
        Ok(Self {
            connection,
            root: root.to_string_lossy().into_owned(),
            seen: HashSet::new(),
        })
    }

    pub fn lookup(
        &mut self,
        relative_path: &Path,
        stamp: FileStamp,
    ) -> Result<Option<CachedMetadata>, String> {
        let path = path_text(relative_path)?;
        self.seen.insert(path.clone());
        self.connection
            .query_row(
                "SELECT artist,title,album,album_artist,compilation,disc_number,track_number,duration_ms
                 FROM tracks WHERE root=?1 AND path=?2 AND size=?3 AND modified_ns=?4
                 AND device=?5 AND inode=?6",
                params![self.root, path, stamp.size as i64, stamp.modified_ns.to_string(),
                    stamp.device as i64, stamp.inode as i64],
                |row| {
                    let duration_ms: Option<i64> = row.get(7)?;
                    Ok(CachedMetadata {
                        artist: row.get(0)?, title: row.get(1)?, album: row.get(2)?,
                        album_artist: row.get(3)?, compilation: row.get(4)?,
                        disc_number: row.get(5)?, track_number: row.get(6)?,
                        duration: duration_ms.map(|value| Duration::from_millis(value as u64)),
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    pub fn store(
        &mut self,
        relative_path: &Path,
        stamp: FileStamp,
        metadata: &CachedMetadata,
    ) -> Result<(), String> {
        let path = path_text(relative_path)?;
        self.seen.insert(path.clone());
        if let Some(old_path) = self
            .connection
            .query_row(
                "SELECT path FROM tracks WHERE root=?1 AND device=?2 AND inode=?3 AND size=?4
             AND modified_ns=?5 AND path<>?6 LIMIT 1",
                params![
                    self.root,
                    stamp.device as i64,
                    stamp.inode as i64,
                    stamp.size as i64,
                    stamp.modified_ns.to_string(),
                    path
                ],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
        {
            self.connection
                .execute(
                    "INSERT INTO aliases(root,old_path,new_path) VALUES(?1,?2,?3)
                 ON CONFLICT(root,old_path) DO UPDATE SET new_path=excluded.new_path",
                    params![self.root, old_path, path],
                )
                .map_err(|error| error.to_string())?;
        }
        self.connection.execute(
            "INSERT INTO tracks(root,path,size,modified_ns,device,inode,artist,title,album,album_artist,compilation,disc_number,track_number,duration_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(root,path) DO UPDATE SET size=excluded.size,modified_ns=excluded.modified_ns,
             device=excluded.device,inode=excluded.inode,artist=excluded.artist,title=excluded.title,
             album=excluded.album,album_artist=excluded.album_artist,compilation=excluded.compilation,
             disc_number=excluded.disc_number,track_number=excluded.track_number,duration_ms=excluded.duration_ms",
            params![self.root, path, stamp.size as i64, stamp.modified_ns.to_string(), stamp.device as i64,
                stamp.inode as i64, metadata.artist, metadata.title, metadata.album, metadata.album_artist,
                metadata.compilation, metadata.disc_number, metadata.track_number,
                metadata.duration.map(|value| value.as_millis() as i64)],
        ).map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction()
            .map_err(|error| error.to_string())?;
        let mut statement = transaction
            .prepare("SELECT path FROM tracks WHERE root=?1")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([&self.root], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        for path in paths.into_iter().filter(|path| !self.seen.contains(path)) {
            transaction
                .execute(
                    "DELETE FROM tracks WHERE root=?1 AND path=?2",
                    params![self.root, path],
                )
                .map_err(|error| error.to_string())?;
        }
        transaction.commit().map_err(|error| error.to_string())
    }
}

fn path_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "non-UTF-8 cache path".to_owned())
}

pub fn resolve_alias(cache_path: &Path, root: &Path, old_path: &Path) -> Option<PathBuf> {
    let connection = Connection::open(cache_path).ok()?;
    let root = root.to_string_lossy();
    let mut current = old_path.to_str()?.to_owned();
    let mut visited = HashSet::new();
    for _ in 0..64 {
        if !visited.insert(current.clone()) {
            return None;
        }
        let next = connection
            .query_row(
                "SELECT new_path FROM aliases WHERE root=?1 AND old_path=?2",
                params![root, current],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten();
        match next {
            Some(next) => current = next,
            None => return (current != old_path.to_str()?).then(|| PathBuf::from(current)),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn validates_entries_by_path_size_mtime_and_identity() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("music");
        fs::create_dir(&root).unwrap();
        let audio = root.join("song.mp3");
        fs::write(&audio, b"audio").unwrap();
        let stamp = FileStamp::from_metadata(&fs::metadata(&audio).unwrap());
        let database = directory.path().join("metadata.sqlite3");
        let metadata = CachedMetadata {
            artist: Some("Artist".into()),
            title: "Song".into(),
            album: None,
            album_artist: None,
            compilation: false,
            disc_number: None,
            track_number: None,
            duration: Some(Duration::from_secs(1)),
        };
        let mut cache = MetadataCache::open(&database, &root).unwrap();
        cache
            .store(Path::new("song.mp3"), stamp, &metadata)
            .unwrap();
        assert_eq!(
            cache.lookup(Path::new("song.mp3"), stamp).unwrap(),
            Some(metadata)
        );
        let replacement = FileStamp {
            inode: stamp.inode + 1,
            ..stamp
        };
        assert_eq!(
            cache.lookup(Path::new("song.mp3"), replacement).unwrap(),
            None
        );
    }

    #[test]
    fn resolves_alias_chains_and_rejects_cycles() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("music");
        fs::create_dir(&root).unwrap();
        let database = directory.path().join("metadata.sqlite3");
        drop(MetadataCache::open(&database, &root).unwrap());
        let connection = Connection::open(&database).unwrap();
        for (old, new) in [("A.mp3", "B.mp3"), ("B.mp3", "C.mp3")] {
            connection
                .execute(
                    "INSERT INTO aliases(root,old_path,new_path) VALUES(?1,?2,?3)",
                    params![root.to_string_lossy(), old, new],
                )
                .unwrap();
        }
        assert_eq!(
            resolve_alias(&database, &root, Path::new("A.mp3")),
            Some("C.mp3".into())
        );
        connection
            .execute(
                "INSERT INTO aliases(root,old_path,new_path) VALUES(?1,'C.mp3','A.mp3')",
                [root.to_string_lossy()],
            )
            .unwrap();
        assert_eq!(resolve_alias(&database, &root, Path::new("A.mp3")), None);
    }
}
