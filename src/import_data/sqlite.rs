use std::{
    ffi::{CStr, CString, c_char, c_int, c_uchar, c_void},
    fs,
    io::ErrorKind,
    path::Path,
    ptr::{self, NonNull},
};

use anyhow::{Context, Result, bail};
use tempfile::TempDir;

use super::Entry;

const OK: c_int = 0;
const ROW: c_int = 100;
const DONE: c_int = 101;
const READ_ONLY: c_int = 1;

#[cfg_attr(windows, link(name = "winsqlite3"))]
#[cfg_attr(target_os = "linux", link(name = "sqlite3"))]
unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        length: c_int,
        statement: *mut *mut c_void,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut c_void) -> c_int;
    fn sqlite3_column_text(statement: *mut c_void, column: c_int) -> *const c_uchar;
    fn sqlite3_column_int64(statement: *mut c_void, column: c_int) -> i64;
    fn sqlite3_finalize(statement: *mut c_void) -> c_int;
}

pub struct Database {
    handle: NonNull<c_void>,
    _snapshot: TempDir,
}

impl Database {
    pub fn snapshot(source: &Path) -> Result<Self> {
        let snapshot = tempfile::Builder::new().prefix("lume-import-").tempdir()?;
        let path = snapshot.path().join("import.sqlite");
        fs::copy(source, &path)
            .context("Close the source browser if its database is in use, then retry.")?;
        // SQLite may update sidecar files even on a read-only connection. Read a private copy.
        for suffix in ["-wal", "-journal"] {
            let mut sidecar = source.as_os_str().to_os_string();
            sidecar.push(suffix);
            let destination = snapshot.path().join(format!("import.sqlite{suffix}"));
            match fs::copy(Path::new(&sidecar), destination) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).context("Could not copy the browser database journal");
                }
            }
        }

        let filename = CString::new(path.to_str().context("Unsupported temporary path")?)?;
        let mut handle = ptr::null_mut();
        let status =
            unsafe { sqlite3_open_v2(filename.as_ptr(), &mut handle, READ_ONLY, ptr::null()) };
        let handle = NonNull::new(handle).context("Could not allocate a SQLite connection")?;
        let db = Self {
            handle,
            _snapshot: snapshot,
        };
        if status != OK {
            bail!("{}", db.error());
        }
        Ok(db)
    }

    fn error(&self) -> String {
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.handle.as_ptr())) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn entries(&self, query: &str) -> Result<Vec<Entry>> {
        let query = CString::new(query)?;
        let mut statement = ptr::null_mut();
        let status = unsafe {
            sqlite3_prepare_v2(
                self.handle.as_ptr(),
                query.as_ptr(),
                -1,
                &mut statement,
                ptr::null_mut(),
            )
        };
        if status != OK {
            bail!("{}", self.error());
        }
        let statement = Statement(NonNull::new(statement).context("Missing SQLite statement")?);
        let mut entries = Vec::new();
        loop {
            match unsafe { sqlite3_step(statement.0.as_ptr()) } {
                DONE => return Ok(entries),
                ROW => entries.extend(Entry::new(
                    &statement.text(0),
                    &statement.text(1),
                    &statement.text(2),
                    unsafe { sqlite3_column_int64(statement.0.as_ptr(), 3) },
                )),
                _ => bail!("{}", self.error()),
            }
        }
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.handle.as_ptr()) };
    }
}

struct Statement(NonNull<c_void>);

impl Statement {
    fn text(&self, column: c_int) -> String {
        let value = unsafe { sqlite3_column_text(self.0.as_ptr(), column) };
        if value.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(value.cast()) }
                .to_string_lossy()
                .into_owned()
        }
    }
}

impl Drop for Statement {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.0.as_ptr()) };
    }
}

#[cfg(test)]
pub(super) fn create_fixture(path: &Path, schema: &str) {
    unsafe extern "C" {
        fn sqlite3_exec(
            db: *mut c_void,
            sql: *const c_char,
            callback: *const c_void,
            context: *mut c_void,
            error: *mut *mut c_char,
        ) -> c_int;
    }

    let path = CString::new(path.to_str().unwrap()).unwrap();
    let schema = CString::new(schema).unwrap();
    let mut db = ptr::null_mut();
    unsafe {
        assert_eq!(
            sqlite3_open_v2(path.as_ptr(), &mut db, 2 | 4, ptr::null()),
            OK
        );
        let written = sqlite3_exec(
            db,
            schema.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        sqlite3_close(db);
        assert_eq!(written, OK);
    }
}
