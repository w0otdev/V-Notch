#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Note;

    #[test]
    fn encrypted_snapshot_round_trips_and_rejects_stale_or_unreadable_data() -> crate::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "vnotch-notes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let path = dir.join("notes.dat");
        let (mut disk, mut book) = Disk::open(path.clone())?;
        let (mut stale, _) = Disk::open(path.clone())?;
        assert!(book.groups.is_empty() && book.notes.is_empty());
        assert!(!path.exists());
        book.groups.push("Bí mật".into());
        book.notes.push(Note {
            group: Some(0),
            title: "Private title".into(),
            text: "Nội dung".into(),
            modified: 123,
            reminder: Some(345),
        });
        disk.save(&book)?;
        let sealed = std::fs::read(&path)?;
        for word in ["Private title", "Bí mật", "Nội dung"] {
            assert!(
                !sealed
                    .windows(word.len())
                    .any(|bytes| bytes == word.as_bytes())
            );
        }
        assert!(stale.save(&Book::default()).is_err());
        assert!(stale.retry(&Book::default()).is_ok());
        assert_eq!(Disk::open(dir.join("notes-conflict.dat"))?.1.notes.len(), 1);
        stale.save(&book)?;
        book.notes[0].title.clear();
        stale.save(&book)?;
        let legacy = std::fs::read(&path)?;
        "Private title".clone_into(&mut book.notes[0].title);
        stale.save(&book)?;
        assert_eq!(std::fs::read(dir.join("notes-legacy.dat"))?, legacy);
        std::fs::remove_file(dir.join("notes-legacy.dat"))?;
        let (mut disk, reopened) = Disk::open(path.clone())?;
        assert_eq!(reopened.notes[0].title, book.notes[0].title);
        assert_eq!(reopened.notes[0].text, book.notes[0].text);
        assert_eq!(reopened.notes[0].reminder, Some(345));
        assert_eq!(reopened.groups, book.groups);
        std::fs::write(&path, &sealed[..sealed.len() / 2])?;
        assert!(Disk::open(path.clone()).is_err());
        assert!(disk.save(&book).is_err());
        assert!(disk.retry(&book).is_err());
        assert_eq!(std::fs::read(&path)?, sealed[..sealed.len() / 2]);
        std::fs::remove_file(dir.join("notes-conflict.dat"))?;
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}

use crate::notes::Book;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use vnotch_core::seam::{CrossProcessLock, SecretProtector};
use vnotch_rust::sys::m03::{Win32CrossProcessLock, Win32SecretProtector};
use vnotch_rust::sys::m05::{atomic_write_checked, has_reparse_point};
use zeroize::Zeroizing;

const ENTROPY: Option<&[u8]> = Some(b"V-Notch/Notes/v1");
const MAX_FILE: u64 = 12 * 1024 * 1024;

struct Disk {
    path: PathBuf,
    previous: Option<Vec<u8>>,
    conflict: Option<Option<Vec<u8>>>,
    legacy: bool,
}

impl Disk {
    fn read(path: &Path) -> crate::Result<Option<Vec<u8>>> {
        if has_reparse_point(path) {
            return Err("invalid notes path".into());
        }
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut data = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut data)?;
        if data.is_empty() || u64::try_from(data.len())? > MAX_FILE {
            return Err("invalid encrypted notes size".into());
        }
        Ok(Some(data))
    }

    fn open(path: PathBuf) -> crate::Result<(Self, Book)> {
        let previous = Self::read(&path)?;
        let mut legacy = false;
        let book = if let Some(bytes) = &previous {
            let clear =
                Zeroizing::new(Win32SecretProtector.unprotect_with_entropy(bytes, ENTROPY)?);
            let book: Book = serde_json::from_slice(&clear).map_err(|_| "invalid notes data")?;
            book.validate()?;
            legacy = !book.notes.is_empty() && book.notes.iter().all(|note| note.title.is_empty());
            book
        } else {
            Book::default()
        };
        Ok((
            Self {
                path,
                previous,
                conflict: None,
                legacy,
            },
            book,
        ))
    }

    fn save(&mut self, book: &Book) -> crate::Result<()> {
        self.write(book, false)
    }

    fn retry(&mut self, book: &Book) -> crate::Result<()> {
        self.write(book, true)
    }

    fn backup(&self, kind: &str, bytes: &[u8]) -> crate::Result<()> {
        let mut path = self.path.with_file_name(format!("notes-{kind}.dat"));
        if path.try_exists()? {
            if Self::read(&path)?.as_deref() == Some(bytes) {
                return Ok(());
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            path = self
                .path
                .with_file_name(format!("notes-{kind}-{stamp}.dat"));
            if path.try_exists()? {
                return Err("notes backup already exists".into());
            }
        }
        atomic_write_checked(&path, bytes)?;
        Ok(())
    }

    fn seal(book: &Book) -> crate::Result<Vec<u8>> {
        book.validate()?;
        let clear = Zeroizing::new(serde_json::to_vec(book)?);
        let sealed = Win32SecretProtector.protect_with_entropy(&clear, ENTROPY)?;
        if sealed.is_empty() || u64::try_from(sealed.len())? > MAX_FILE {
            return Err("invalid encrypted notes size".into());
        }
        Ok(sealed)
    }

    fn write(&mut self, book: &Book, retry: bool) -> crate::Result<()> {
        let sealed = Self::seal(book)?;
        let _guard = Win32CrossProcessLock.acquire(r"Local\VNotch.Notes.Write", 2500)?;
        let current = Self::read(&self.path)?;
        let has_titles = book.notes.iter().any(|note| !note.title.is_empty());
        if current != self.previous {
            if !retry || self.conflict.as_ref() != Some(&current) {
                self.conflict = Some(current);
                return Err("notes changed outside this session".into());
            }
            if let Some(bytes) = current {
                let (external, _) = Self::open(self.path.clone())?;
                if external.previous.as_ref() != Some(&bytes) {
                    return Err("notes changed during retry".into());
                }
                self.backup("conflict", &bytes)?;
            }
        } else if self.legacy
            && has_titles
            && let Some(bytes) = &self.previous
        {
            self.backup("legacy", bytes)?;
        }
        atomic_write_checked(&self.path, &sealed)?;
        self.legacy = !has_titles && !book.notes.is_empty();
        self.conflict = None;
        self.previous = Some(sealed);
        Ok(())
    }
}

pub enum Reply {
    Opened(Book),
    Saved,
    Conflict,
    Failed,
}

pub struct Store {
    send: Option<Sender<(Book, bool)>>,
    pub replies: Receiver<Reply>,
    worker: Option<JoinHandle<()>>,
}

impl Store {
    pub fn open(profile: &Path) -> crate::Result<Self> {
        let path = profile.join("notes.dat");
        let (send, requests) = bounded(1);
        let (replies, receive) = unbounded();
        let worker = thread::Builder::new().name("notes".into()).spawn(move || {
            let (mut disk, book) = match Disk::open(path) {
                Ok(opened) => opened,
                Err(error) => {
                    crate::media::report(format_args!("Open notes: {error}"));
                    let _ = replies.send(Reply::Failed);
                    return;
                }
            };
            if replies.send(Reply::Opened(book)).is_err() {
                return;
            }
            let mut unsaved = None;
            for (snapshot, retry) in requests {
                let result = if retry {
                    disk.retry(&snapshot)
                } else {
                    disk.save(&snapshot)
                };
                let reply = match result {
                    Ok(()) => {
                        unsaved = None;
                        Reply::Saved
                    }
                    Err(error) => {
                        crate::media::report(format_args!("Save notes: {error}"));
                        unsaved = Some(snapshot);
                        if disk.conflict.is_some() {
                            Reply::Conflict
                        } else {
                            Reply::Failed
                        }
                    }
                };
                if replies.send(reply).is_err() {
                    break;
                }
            }
            if let Some(book) = unsaved
                && let Err(error) =
                    Disk::seal(&book).and_then(|bytes| disk.backup("recovery", &bytes))
            {
                crate::media::report(format_args!("Recover notes at shutdown: {error}"));
            }
        })?;
        Ok(Self {
            send: Some(send),
            replies: receive,
            worker: Some(worker),
        })
    }

    pub fn save(&self, book: &Book, retry: bool) -> bool {
        self.send
            .as_ref()
            .is_some_and(|send| send.try_send((book.clone(), retry)).is_ok())
    }

    pub fn finish(&mut self, book: &Book) {
        if self
            .send
            .as_ref()
            .is_none_or(|send| send.send((book.clone(), false)).is_err())
        {
            crate::media::report(format_args!("Notes worker unavailable at shutdown"));
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.send.take();
        if self
            .worker
            .take()
            .is_some_and(|thread| thread.join().is_err())
        {
            crate::media::report(format_args!("Notes worker terminated unexpectedly"));
        }
    }
}
