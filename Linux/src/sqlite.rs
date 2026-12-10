//! Just enough SQLite to read other browsers' history: the system's libsqlite3, which WebKitGTK
//! already brings, rather than a crate.
use std::ffi::{c_char, c_int, c_uchar, c_void, CStr, CString};
use std::path::Path;

#[link(name = "sqlite3")]
extern "C" {
    fn sqlite3_open_v2(name: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, len: c_int, stmt: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
    fn sqlite3_step(stmt: *mut c_void) -> c_int;
    fn sqlite3_column_count(stmt: *mut c_void) -> c_int;
    fn sqlite3_column_text(stmt: *mut c_void, i: c_int) -> *const c_uchar;
    fn sqlite3_finalize(stmt: *mut c_void) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
}

const ROW: c_int = 100;

/// Each row of a query on a file, every column as text ("" for NULL); nothing if it can't be read.
pub fn query(file: &Path, sql: &str) -> Vec<Vec<String>> {
    let (Some(name), Ok(sql)) = (file.to_str().and_then(|f| CString::new(f).ok()), CString::new(sql)) else { return vec![] };
    let mut out = vec![];
    // SAFETY: the handles are used only between their open and close, the text copied before the next step.
    unsafe {
        let mut db = std::ptr::null_mut();
        // Read and write (2) with create (4): a copy's write-ahead log is folded in when it opens.
        if sqlite3_open_v2(name.as_ptr(), &mut db, 2 | 4, std::ptr::null()) == 0 {
            let mut stmt = std::ptr::null_mut();
            if sqlite3_prepare_v2(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) == 0 {
                while sqlite3_step(stmt) == ROW {
                    let row = (0..sqlite3_column_count(stmt)).map(|i| {
                        let text = sqlite3_column_text(stmt, i);
                        if text.is_null() { String::new() } else { CStr::from_ptr(text.cast()).to_string_lossy().into_owned() }
                    });
                    out.push(row.collect());
                }
            }
            sqlite3_finalize(stmt);
        }
        sqlite3_close(db);
    }
    out
}

/// The same on a copy, with its log, as the browser may have the file open and locked.
// shortcut: the file and its log are copied one after the other, so a write between them can leave the copy's newest pages out; fine for an import.
pub fn read(file: &Path, sql: &str) -> Vec<Vec<String>> {
    // In a folder of its own that only you may open (mkdtemp, 0700), not a name anyone can guess
    // in the shared /tmp, and gone after with the log SQLite makes beside it.
    let Some(dir) = gtk::glib::mkdtemp(gtk::glib::tmp_dir().join("search-import-XXXXXX")) else { return vec![] };
    let copy = dir.join("copy.sqlite");
    let log = |p: &Path| p.with_file_name(format!("{}-wal", p.file_name().unwrap_or_default().to_string_lossy()));
    let rows = match std::fs::copy(file, &copy) {
        Ok(_) => {
            let _ = std::fs::copy(log(file), log(&copy));
            query(&copy, sql)
        }
        Err(_) => vec![],
    };
    let _ = std::fs::remove_dir_all(&dir);
    rows
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads() {
        let file = std::env::temp_dir().join(format!("search-sqlite-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        super::query(&file, "CREATE TABLE urls (url TEXT, title TEXT, n INTEGER)");
        super::query(&file, "INSERT INTO urls VALUES ('https://a.example/', 'A', 3), ('https://b.example/', NULL, 1)");
        let rows = super::read(&file, "SELECT url, title, n FROM urls ORDER BY n DESC");
        assert_eq!(rows, vec![vec!["https://a.example/", "A", "3"], vec!["https://b.example/", "", "1"]]);
        assert!(super::read(&file.with_extension("none"), "SELECT 1").is_empty());
        let _ = std::fs::remove_file(&file);
    }
}
