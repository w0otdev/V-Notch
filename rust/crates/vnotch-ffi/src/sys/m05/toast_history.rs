//! Read the original toast XML by identity. The notification listener exposes visuals only.

use std::ffi::{CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr;

#[link(name = "winsqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        name: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        bytes: c_int,
        stmt: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_finalize(stmt: *mut c_void) -> c_int;
    fn sqlite3_bind_int64(stmt: *mut c_void, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_text(
        stmt: *mut c_void,
        index: c_int,
        value: *const c_char,
        bytes: c_int,
        destructor: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> c_int;
    fn sqlite3_step(stmt: *mut c_void) -> c_int;
    fn sqlite3_column_bytes(stmt: *mut c_void, column: c_int) -> c_int;
    fn sqlite3_column_blob(stmt: *mut c_void, column: c_int) -> *const c_void;
}

struct Connection(*mut c_void);
impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: Owns the connection returned by open_v2, including on open failure.
        unsafe { sqlite3_close(self.0) };
    }
}

struct Statement(*mut c_void);
impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: The owning connection and bound text outlive this statement.
        unsafe { sqlite3_finalize(self.0) };
    }
}

pub(super) fn toast_payload(id: u32, app_id: &str, creation_filetime: i64) -> Option<Vec<u8>> {
    const READ_ONLY: c_int = 1;
    let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join(r"Microsoft\Windows\Notifications\wpndatabase.db");
    let path = CString::new(path.to_str()?).ok()?;
    let mut db = Connection(ptr::null_mut());
    // SAFETY: path is terminated; the guard closes even a partially opened connection.
    if unsafe { sqlite3_open_v2(path.as_ptr(), &raw mut db.0, READ_ONLY, ptr::null()) } != 0 {
        return None;
    }
    read_payload(&db, id, app_id, creation_filetime)
}

fn read_payload(db: &Connection, id: u32, app_id: &str, creation_filetime: i64) -> Option<Vec<u8>> {
    let app = CString::new(app_id).ok()?;
    let mut statement = Statement(ptr::null_mut());
    let sql = c"SELECT n.Payload FROM Notification AS n
        JOIN NotificationHandler AS h ON h.RecordId = n.HandlerId
        WHERE n.Id = ?1 AND h.PrimaryId = ?2 AND n.Type = 'toast'
        AND n.ArrivalTime / 10000 = ?3 AND length(n.Payload) BETWEEN 1 AND 1048576";

    // SAFETY: Inputs are terminated. SQLite borrows app until finalize (SQLITE_STATIC).
    // A row's blob remains valid until the next step/finalize. Copy it while both guards live.
    unsafe {
        const ROW: c_int = 100;
        if sqlite3_prepare_v2(
            db.0,
            sql.as_ptr(),
            -1,
            &raw mut statement.0,
            ptr::null_mut(),
        ) != 0
            || sqlite3_bind_int64(statement.0, 1, i64::from(id)) != 0
            || sqlite3_bind_text(statement.0, 2, app.as_ptr(), -1, None) != 0
            || sqlite3_bind_int64(statement.0, 3, creation_filetime / 10_000) != 0
            || sqlite3_step(statement.0) != ROW
        {
            return None;
        }
        let data = sqlite3_column_blob(statement.0, 0).cast::<u8>();
        let len = usize::try_from(sqlite3_column_bytes(statement.0, 0)).ok()?;
        if data.is_null() || !(1..=1_048_576).contains(&len) {
            return None;
        }
        Some(std::slice::from_raw_parts(data, len).to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_lookup_requires_the_selected_id_source_and_creation_time() {
        let mut db = Connection(ptr::null_mut());
        let schema = [
            c"CREATE TABLE NotificationHandler (RecordId INTEGER, PrimaryId TEXT)",
            c"CREATE TABLE Notification (Id INTEGER, HandlerId INTEGER, ArrivalTime INTEGER, Type TEXT, Payload BLOB)",
            c"INSERT INTO NotificationHandler VALUES (1, 'Chrome'), (2, 'Firefox')",
            c"INSERT INTO Notification VALUES (21, 1, 50000, 'toast', 'tab-a'), (22, 1, 50000, 'toast', 'tab-b'), (23, 2, 50000, 'toast', 'tab-c')",
        ];
        // SAFETY: The database is private to this test. Statements borrow only static SQL.
        unsafe {
            assert_eq!(
                sqlite3_open_v2(c":memory:".as_ptr(), &raw mut db.0, 6, ptr::null()),
                0
            );
            for sql in schema {
                let mut stmt = Statement(ptr::null_mut());
                assert_eq!(
                    sqlite3_prepare_v2(db.0, sql.as_ptr(), -1, &raw mut stmt.0, ptr::null_mut()),
                    0
                );
                assert_eq!(sqlite3_step(stmt.0), 101);
            }
        }
        assert_eq!(
            read_payload(&db, 22, "Chrome", 50000).as_deref(),
            Some(b"tab-b".as_slice())
        );
        assert!(read_payload(&db, 22, "Firefox", 50000).is_none());
        assert!(read_payload(&db, 22, "Chrome", 60000).is_none());
        assert!(read_payload(&db, 24, "Chrome", 50000).is_none());
    }
}
