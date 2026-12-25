/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/.
 */
//! Minimal 64-bit `libsqlite3` HLE for the experimental ARM64 runtime.
//!
//! Unity's newer iOS builds embed SQLite.swift (via TapFriends / XDSDK),
//! which links against the system `libsqlite3.dylib`. The 32-bit HLE in
//! `frameworks/libsqlite3.rs` runs on the old `Environment`/32-bit pointer
//! model, so this module mirrors the same rusqlite-backed approach for
//! 64-bit guest pointers and the `Arm64Session` memory API.

use crate::arm64_session::Arm64Session;
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const SQLITE_OK: i32 = 0;
const SQLITE_ERROR: i32 = 1;
const SQLITE_ROW: i32 = 100;
const SQLITE_DONE: i32 = 101;
const SQLITE_MISUSE: i32 = 21;

static CONNECTIONS: Mutex<Option<HashMap<u64, Connection>>> = Mutex::new(None);
static STATEMENTS: Mutex<Option<HashMap<u64, StmtEntry>>> = Mutex::new(None);
static ERRORS: Mutex<Option<HashMap<u64, ErrorEntry>>> = Mutex::new(None);
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(0x6a00_0000_0001);
static CACHE: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

fn next_handle() -> u64 {
    NEXT_HANDLE.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
enum BindValue {
    Int(i64),
    Double(f64),
    Text(String),
    Blob(Vec<u8>),
    Null,
}

#[derive(Clone)]
enum ColumnValue {
    Int(i64),
    Double(f64),
    Text(String),
    Blob(Vec<u8>),
    Null,
}

struct StmtEntry {
    db_handle: u64,
    sql: String,
    sql_guest_ptr: u64,
    parameter_count: i32,
    parameter_names: Vec<Option<String>>,
    declared_column_count: i32,
    column_names: Vec<String>,
    column_name_ptrs: HashMap<i32, u64>,
    column_text_ptrs: HashMap<i32, u64>,
    bindings: HashMap<usize, BindValue>,
    columns: Vec<ColumnValue>,
    row_index: usize,
    done: bool,
}

struct ErrorEntry {
    code: i32,
    msg: String,
    guest_ptr: u64,
}

fn with_connections<T>(f: impl FnOnce(&mut HashMap<u64, Connection>) -> T) -> T {
    let mut guard = CONNECTIONS.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    f(map)
}

fn with_statements<T>(f: impl FnOnce(&mut HashMap<u64, StmtEntry>) -> T) -> T {
    let mut guard = STATEMENTS.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    f(map)
}

fn with_errors<T>(f: impl FnOnce(&mut HashMap<u64, ErrorEntry>) -> T) -> T {
    let mut guard = ERRORS.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    f(map)
}

fn sqlite_error_code(err: &rusqlite::Error) -> i32 {
    match err {
        rusqlite::Error::SqliteFailure(e, _) => e.extended_code,
        _ => SQLITE_ERROR,
    }
}

fn set_error_code(db: u64, code: i32) {
    with_errors(|map| {
        let entry = map.entry(db).or_insert_with(|| ErrorEntry {
            code: SQLITE_OK,
            msg: String::new(),
            guest_ptr: 0,
        });
        entry.code = code;
    });
}

fn set_error(db: u64, code: i32, msg: String) {
    if std::env::var_os("POMEHLE_ARM64_SQLITE_TRACE").is_some() {
        eprintln!("[sqlite] error db={db:#x} code={code}: {msg}");
    }
    with_errors(|map| {
        let entry = map.entry(db).or_insert_with(|| ErrorEntry {
            code: SQLITE_OK,
            msg: String::new(),
            guest_ptr: 0,
        });
        entry.code = code;
        if entry.msg != msg {
            entry.msg = msg;
            entry.guest_ptr = 0;
        }
    });
}

fn sqlite_code_ok(code: i32) -> bool {
    code == SQLITE_OK || code == SQLITE_ROW || code == SQLITE_DONE
}

impl Arm64Session {
    fn sqlite_trace(&self) -> bool {
        std::env::var_os("POMEHLE_ARM64_SQLITE_TRACE").is_some()
    }

    fn sqlite_read_cstring(&self, ptr: u64) -> String {
        if ptr == 0 {
            return String::new();
        }
        let mut bytes = Vec::new();
        let mut offset = 0u64;
        while bytes.len() < 65536 {
            let chunk = match self.mem.read_bytes(ptr.wrapping_add(offset), 256) {
                Some(chunk) => chunk,
                None => match self.mem.read_bytes(ptr.wrapping_add(offset), 1) {
                    Some(chunk) => chunk,
                    None => break,
                },
            };
            if chunk.is_empty() {
                break;
            }
            if let Some(pos) = chunk.iter().position(|&b| b == 0) {
                bytes.extend_from_slice(&chunk[..pos]);
                break;
            }
            bytes.extend_from_slice(&chunk);
            offset += chunk.len() as u64;
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn sqlite_read_bytes(&self, ptr: u64, len: usize) -> Vec<u8> {
        if ptr == 0 || len == 0 {
            return Vec::new();
        }
        self.mem.read_bytes(ptr, len).unwrap_or_default()
    }

    fn sqlite_alloc_bytes(&mut self, bytes: &[u8], nul: bool) -> Result<u64, String> {
        let len = bytes.len() + if nul { 1 } else { 0 };
        let addr = self.alloc_heap(len.max(1) as u64, 8)?;
        if !bytes.is_empty() {
            self.mem
                .write_bytes(addr, bytes)
                .ok_or_else(|| "sqlite: guest write failed".to_string())?;
        }
        if nul {
            self.mem
                .write_bytes(addr + bytes.len() as u64, &[0])
                .ok_or_else(|| "sqlite: guest nul write failed".to_string())?;
        }
        Ok(addr)
    }

    fn sqlite_alloc_cached_string(&mut self, text: &str) -> Result<u64, String> {
        {
            let mut guard = CACHE.lock().unwrap();
            let map = guard.get_or_insert_with(HashMap::new);
            if let Some(&ptr) = map.get(text) {
                return Ok(ptr);
            }
        }
        let ptr = self.sqlite_alloc_bytes(text.as_bytes(), true)?;
        let mut guard = CACHE.lock().unwrap();
        let map = guard.get_or_insert_with(HashMap::new);
        map.insert(text.to_string(), ptr);
        Ok(ptr)
    }

    fn sqlite_write_u64(&mut self, addr: u64, value: u64) -> Result<(), String> {
        if addr == 0 {
            return Ok(());
        }
        self.mem
            .write_u64(addr, value)
            .ok_or_else(|| format!("sqlite: bad guest pointer {addr:#x}"))
    }

    fn sqlite_db_path(&self, filename: &str) -> String {
        if filename == ":memory:" || filename.is_empty() {
            return ":memory:".to_string();
        }
        let safe_name = filename
            .replace(['/', '\\', ':'], "_")
            .trim_start_matches('_')
            .to_string();
        let namespace = std::env::var("POMEHLE_SQLITE_NAMESPACE")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.bundle_identifier())
            .replace(['/', '\\', ':', ' '], "_");
        let dir = crate::paths::user_data_base_path().join("PomeHLE_sqlite");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            log!(
                "arm64 libsqlite3: failed to create sqlite dir {:?}: {}",
                dir,
                e
            );
        }
        dir.join(format!("{}_{}", namespace, safe_name))
            .to_string_lossy()
            .into_owned()
    }

    fn sqlite_open(&mut self, filename_ptr: u64, pp_db: u64, flags: i32) -> Result<(), String> {
        let filename = self.sqlite_read_cstring(filename_ptr);
        let path = self.sqlite_db_path(&filename);
        log!(
            "arm64 libsqlite3: sqlite3_open {:?} => {:?} (flags {flags:#x})",
            filename,
            path
        );
        let result = match Connection::open(&path) {
            Ok(conn) => {
                let handle = next_handle();
                with_connections(|map| {
                    map.insert(handle, conn);
                });
                self.sqlite_write_u64(pp_db, handle)?;
                SQLITE_OK
            }
            Err(e) => {
                let code = sqlite_error_code(&e);
                set_error(0, code, format!("{e}"));
                self.sqlite_write_u64(pp_db, 0)?;
                SQLITE_ERROR
            }
        };
        self.cpu.set_reg(0, result as u64);
        Ok(())
    }

    fn sqlite_prepare(
        &mut self,
        db: u64,
        sql_ptr: u64,
        n_byte: i32,
        pp_stmt: u64,
        pp_tail: u64,
    ) -> Result<(), String> {
        let sql = if n_byte > 0 {
            String::from_utf8_lossy(&self.sqlite_read_bytes(sql_ptr, n_byte as usize)).into_owned()
        } else {
            self.sqlite_read_cstring(sql_ptr)
        };
        if self.sqlite_trace() {
            eprintln!(
                "[sqlite] prepare db={db:#x}: {}",
                &sql[..sql.len().min(160)]
            );
        }
        let mut param_count = 0i32;
        let mut param_names = Vec::new();
        let mut col_count = 0i32;
        let mut col_names = Vec::new();
        let prepared = with_connections(|map| match map.get(&db) {
            Some(conn) => match conn.prepare(&sql) {
                Ok(stmt) => {
                    param_count = stmt.parameter_count() as i32;
                    param_names = (1..=stmt.parameter_count())
                        .map(|i| stmt.parameter_name(i).map(str::to_owned))
                        .collect();
                    col_count = stmt.column_count() as i32;
                    col_names = (0..stmt.column_count())
                        .map(|i| stmt.column_name(i).map(str::to_owned).unwrap_or_default())
                        .collect();
                    Ok(())
                }
                Err(e) => Err(e),
            },
            None => Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(21),
                Some("no such connection".to_string()),
            )),
        });
        match prepared {
            Ok(()) => {
                let stmt_handle = next_handle();
                let sql_guest_ptr = self.sqlite_alloc_bytes(sql.as_bytes(), true)?;
                with_statements(|map| {
                    map.insert(
                        stmt_handle,
                        StmtEntry {
                            db_handle: db,
                            sql,
                            sql_guest_ptr,
                            parameter_count: param_count,
                            parameter_names: param_names,
                            declared_column_count: col_count,
                            column_names: col_names,
                            column_name_ptrs: HashMap::new(),
                            column_text_ptrs: HashMap::new(),
                            bindings: HashMap::new(),
                            columns: Vec::new(),
                            row_index: 0,
                            done: false,
                        },
                    );
                });
                self.sqlite_write_u64(pp_stmt, stmt_handle)?;
                if pp_tail != 0 {
                    // Only a single statement is prepared; report no tail.
                    self.sqlite_write_u64(pp_tail, 0)?;
                }
                set_error_code(db, SQLITE_OK);
                self.cpu.set_reg(0, SQLITE_OK as u64);
            }
            Err(e) => {
                let code = sqlite_error_code(&e);
                set_error(db, code, format!("{e}"));
                self.sqlite_write_u64(pp_stmt, 0)?;
                if pp_tail != 0 {
                    self.sqlite_write_u64(pp_tail, 0)?;
                }
                self.cpu.set_reg(0, code as u64);
            }
        }
        Ok(())
    }

    fn sqlite_step(&mut self, stmt_handle: u64) -> Result<(), String> {
        let (db_handle, sql, bindings, target_row) = {
            let mut found = None;
            with_statements(|map| {
                if let Some(entry) = map.get(&stmt_handle) {
                    if entry.done {
                        found = Some((
                            entry.db_handle,
                            entry.sql.clone(),
                            entry.bindings.clone(),
                            usize::MAX,
                        ));
                    } else {
                        found = Some((
                            entry.db_handle,
                            entry.sql.clone(),
                            entry.bindings.clone(),
                            entry.row_index,
                        ));
                    }
                }
            });
            match found {
                Some((db, sql, bindings, usize::MAX)) => {
                    self.cpu.set_reg(0, SQLITE_DONE as u64);
                    return Ok(());
                }
                Some(value) => value,
                None => {
                    self.cpu.set_reg(0, SQLITE_MISUSE as u64);
                    return Ok(());
                }
            }
        };
        let outcome = with_connections(|conns| {
            let Some(conn) = conns.get(&db_handle) else {
                return Err((SQLITE_ERROR, "no such connection".to_string()));
            };
            let mut real_stmt = conn
                .prepare(&sql)
                .map_err(|e| (sqlite_error_code(&e), format!("{e}")))?;
            for (idx, val) in &bindings {
                let result = match val {
                    BindValue::Int(v) => real_stmt.raw_bind_parameter(*idx, *v),
                    BindValue::Double(v) => real_stmt.raw_bind_parameter(*idx, *v),
                    BindValue::Text(v) => real_stmt.raw_bind_parameter(*idx, v.as_str()),
                    BindValue::Blob(v) => real_stmt.raw_bind_parameter(*idx, v.as_slice()),
                    BindValue::Null => real_stmt.raw_bind_parameter(*idx, rusqlite::types::Null),
                };
                if let Err(e) = result {
                    return Err((sqlite_error_code(&e), format!("{e}")));
                }
            }
            let col_count = real_stmt.column_count();
            if col_count == 0 {
                real_stmt
                    .raw_execute()
                    .map_err(|e| (sqlite_error_code(&e), format!("{e}")))?;
                return Ok(StepOutcome::Done);
            }
            let mut rows = real_stmt.raw_query();
            let mut row_result = rows.next();
            for _ in 0..target_row {
                match row_result {
                    Ok(Some(_)) => row_result = rows.next(),
                    other => {
                        row_result = other;
                        break;
                    }
                }
            }
            match row_result {
                Ok(Some(row)) => {
                    let mut columns = Vec::with_capacity(col_count);
                    for i in 0..col_count {
                        let value = match row.get_ref(i) {
                            Ok(rusqlite::types::ValueRef::Null) => ColumnValue::Null,
                            Ok(rusqlite::types::ValueRef::Integer(v)) => ColumnValue::Int(v),
                            Ok(rusqlite::types::ValueRef::Real(v)) => ColumnValue::Double(v),
                            Ok(rusqlite::types::ValueRef::Text(v)) => {
                                ColumnValue::Text(String::from_utf8_lossy(v).into_owned())
                            }
                            Ok(rusqlite::types::ValueRef::Blob(v)) => ColumnValue::Blob(v.to_vec()),
                            Err(_) => ColumnValue::Null,
                        };
                        columns.push(value);
                    }
                    Ok(StepOutcome::Row(columns))
                }
                Ok(None) => Ok(StepOutcome::Done),
                Err(e) => Err((sqlite_error_code(&e), format!("{e}"))),
            }
        });
        match outcome {
            Ok(StepOutcome::Row(columns)) => {
                with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt_handle) {
                        entry.row_index = target_row + 1;
                        entry.columns = columns;
                        entry.column_text_ptrs.clear();
                    }
                });
                set_error_code(db_handle, SQLITE_OK);
                self.cpu.set_reg(0, SQLITE_ROW as u64);
            }
            Ok(StepOutcome::Done) => {
                with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt_handle) {
                        entry.done = true;
                        entry.columns.clear();
                        entry.column_text_ptrs.clear();
                    }
                });
                set_error_code(db_handle, SQLITE_OK);
                self.cpu.set_reg(0, SQLITE_DONE as u64);
            }
            Err((code, msg)) => {
                set_error(db_handle, code, msg);
                self.cpu.set_reg(0, code as u64);
            }
        }
        Ok(())
    }

    fn sqlite_column_text_ptr(&mut self, stmt: u64, col: i32) -> Result<u64, String> {
        let (value, cached) = {
            let mut result = (None, None);
            with_statements(|map| {
                if let Some(entry) = map.get(&stmt) {
                    let text = match entry.columns.get(col.max(0) as usize) {
                        Some(ColumnValue::Text(v)) => Some(v.clone()),
                        Some(ColumnValue::Int(v)) => Some(v.to_string()),
                        Some(ColumnValue::Double(v)) => Some(v.to_string()),
                        Some(ColumnValue::Blob(v)) => Some(String::from_utf8_lossy(v).into_owned()),
                        _ => None,
                    };
                    result = (text, entry.column_text_ptrs.get(&col).copied());
                }
            });
            result
        };
        if let Some(ptr) = cached {
            return Ok(ptr);
        }
        let Some(text) = value else {
            return Ok(0);
        };
        let ptr = self.sqlite_alloc_bytes(text.as_bytes(), true)?;
        with_statements(|map| {
            if let Some(entry) = map.get_mut(&stmt) {
                entry.column_text_ptrs.insert(col, ptr);
            }
        });
        Ok(ptr)
    }

    fn sqlite_column_name_ptr(&mut self, stmt: u64, col: i32) -> Result<u64, String> {
        let (name, cached) = {
            let mut result = (String::new(), None);
            with_statements(|map| {
                if let Some(entry) = map.get(&stmt) {
                    result = (
                        entry
                            .column_names
                            .get(col.max(0) as usize)
                            .cloned()
                            .unwrap_or_default(),
                        entry.column_name_ptrs.get(&col).copied(),
                    );
                }
            });
            result
        };
        if let Some(ptr) = cached {
            return Ok(ptr);
        }
        let ptr = self.sqlite_alloc_bytes(name.as_bytes(), true)?;
        with_statements(|map| {
            if let Some(entry) = map.get_mut(&stmt) {
                entry.column_name_ptrs.insert(col, ptr);
            }
        });
        Ok(ptr)
    }

    pub(crate) fn dispatch_arm64_sqlite(&mut self, name: &str) -> Result<bool, String> {
        if !name.starts_with("_sqlite3_") {
            return Ok(false);
        }
        match name {
            "_sqlite3_open" => {
                let filename = self.cpu.reg(0);
                let pp_db = self.cpu.reg(1);
                self.sqlite_open(filename, pp_db, 0)?;
            }
            "_sqlite3_open_v2" => {
                let filename = self.cpu.reg(0);
                let pp_db = self.cpu.reg(1);
                let flags = self.cpu.reg(2) as i32;
                self.sqlite_open(filename, pp_db, flags)?;
            }
            "_sqlite3_close" | "_sqlite3_close_v2" => {
                let db = self.cpu.reg(0);
                let removed = with_connections(|map| map.remove(&db).is_some());
                if removed {
                    with_errors(|map| {
                        map.remove(&db);
                    });
                }
                self.cpu
                    .set_reg(0, if removed { SQLITE_OK } else { SQLITE_ERROR } as u64);
            }
            "_sqlite3_exec" => {
                let db = self.cpu.reg(0);
                let sql_ptr = self.cpu.reg(1);
                let errmsg_ptr = self.cpu.reg(4);
                let sql = self.sqlite_read_cstring(sql_ptr);
                if self.sqlite_trace() {
                    eprintln!("[sqlite] exec db={db:#x}: {}", &sql[..sql.len().min(160)]);
                }
                let outcome = with_connections(|map| match map.get(&db) {
                    Some(conn) => conn
                        .execute_batch(&sql)
                        .map_err(|e| (sqlite_error_code(&e), format!("{e}"))),
                    None => Err((SQLITE_ERROR, "no such connection".to_string())),
                });
                match outcome {
                    Ok(()) => {
                        if errmsg_ptr != 0 {
                            self.sqlite_write_u64(errmsg_ptr, 0)?;
                        }
                        set_error_code(db, SQLITE_OK);
                        self.cpu.set_reg(0, SQLITE_OK as u64);
                    }
                    Err((code, msg)) => {
                        set_error(db, code, msg);
                        if errmsg_ptr != 0 {
                            self.sqlite_write_u64(errmsg_ptr, 0)?;
                        }
                        self.cpu.set_reg(0, code as u64);
                    }
                }
            }
            "_sqlite3_prepare" | "_sqlite3_prepare_v2" => {
                let db = self.cpu.reg(0);
                let sql_ptr = self.cpu.reg(1);
                let n_byte = self.cpu.reg(2) as i32;
                let pp_stmt = self.cpu.reg(3);
                let pp_tail = self.cpu.reg(4);
                self.sqlite_prepare(db, sql_ptr, n_byte, pp_stmt, pp_tail)?;
            }
            "_sqlite3_bind_int" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let value = self.cpu.reg(2) as i32 as i64;
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry
                            .bindings
                            .insert(index.max(1) as usize, BindValue::Int(value));
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_int64" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let value = self.cpu.reg(2) as i64;
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry
                            .bindings
                            .insert(index.max(1) as usize, BindValue::Int(value));
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_double" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let value = f64::from_bits(self.cpu.vector_reg(0)[0]);
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry
                            .bindings
                            .insert(index.max(1) as usize, BindValue::Double(value));
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_text" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let text_ptr = self.cpu.reg(2);
                let n_bytes = self.cpu.reg(3) as i32;
                let value = if text_ptr == 0 {
                    BindValue::Null
                } else if n_bytes < 0 {
                    BindValue::Text(self.sqlite_read_cstring(text_ptr))
                } else {
                    BindValue::Text(
                        String::from_utf8_lossy(
                            &self.sqlite_read_bytes(text_ptr, n_bytes as usize),
                        )
                        .into_owned(),
                    )
                };
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry.bindings.insert(index.max(1) as usize, value);
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_blob" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let blob_ptr = self.cpu.reg(2);
                let n_bytes = self.cpu.reg(3) as i32;
                let value = if blob_ptr == 0 {
                    BindValue::Null
                } else {
                    BindValue::Blob(self.sqlite_read_bytes(blob_ptr, n_bytes.max(0) as usize))
                };
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry.bindings.insert(index.max(1) as usize, value);
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_null" => {
                let stmt = self.cpu.reg(0);
                let index = self.cpu.reg(1) as i32;
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry
                            .bindings
                            .insert(index.max(1) as usize, BindValue::Null);
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_bind_parameter_count" => {
                let stmt = self.cpu.reg(0);
                let count = with_statements(|map| {
                    map.get(&stmt)
                        .map(|entry| entry.parameter_count)
                        .unwrap_or(0)
                });
                self.cpu.set_reg(0, count as u64);
            }
            "_sqlite3_bind_parameter_index" => {
                let stmt = self.cpu.reg(0);
                let name_ptr = self.cpu.reg(1);
                let wanted = self.sqlite_read_cstring(name_ptr);
                let index = with_statements(|map| {
                    map.get(&stmt)
                        .and_then(|entry| {
                            entry.parameter_names.iter().position(|name| {
                                name.as_deref().map_or(false, |name| {
                                    name == wanted
                                        || name.trim_start_matches([':', '@', '$']) == wanted
                                        || wanted.trim_start_matches([':', '@', '$'])
                                            == name.trim_start_matches([':', '@', '$'])
                                })
                            })
                        })
                        .map(|pos| pos as i32 + 1)
                        .unwrap_or(0)
                });
                self.cpu.set_reg(0, index as u64);
            }
            "_sqlite3_step" => {
                let stmt = self.cpu.reg(0);
                self.sqlite_step(stmt)?;
            }
            "_sqlite3_reset" => {
                let stmt = self.cpu.reg(0);
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry.done = false;
                        entry.row_index = 0;
                        entry.columns.clear();
                        entry.column_text_ptrs.clear();
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_clear_bindings" => {
                let stmt = self.cpu.reg(0);
                let ok = with_statements(|map| {
                    if let Some(entry) = map.get_mut(&stmt) {
                        entry.bindings.clear();
                        true
                    } else {
                        false
                    }
                });
                self.cpu
                    .set_reg(0, if ok { SQLITE_OK } else { SQLITE_MISUSE } as u64);
            }
            "_sqlite3_finalize" => {
                let stmt = self.cpu.reg(0);
                with_statements(|map| {
                    map.remove(&stmt);
                });
                self.cpu.set_reg(0, SQLITE_OK as u64);
            }
            "_sqlite3_column_count" => {
                let stmt = self.cpu.reg(0);
                let count = with_statements(|map| {
                    map.get(&stmt)
                        .map(|entry| entry.declared_column_count)
                        .unwrap_or(0)
                });
                self.cpu.set_reg(0, count as u64);
            }
            "_sqlite3_data_count" => {
                let stmt = self.cpu.reg(0);
                let count = with_statements(|map| {
                    map.get(&stmt)
                        .map(|entry| entry.columns.len() as i32)
                        .unwrap_or(0)
                });
                self.cpu.set_reg(0, count as u64);
            }
            "_sqlite3_column_int" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let value = with_statements(|map| {
                    match map
                        .get(&stmt)
                        .and_then(|entry| entry.columns.get(col.max(0) as usize))
                    {
                        Some(ColumnValue::Int(v)) => *v as i32,
                        Some(ColumnValue::Double(v)) => *v as i32,
                        Some(ColumnValue::Text(v)) => v.trim().parse::<i32>().unwrap_or(0),
                        _ => 0,
                    }
                });
                self.cpu.set_reg(0, value as u64);
            }
            "_sqlite3_column_int64" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let value = with_statements(|map| {
                    match map
                        .get(&stmt)
                        .and_then(|entry| entry.columns.get(col.max(0) as usize))
                    {
                        Some(ColumnValue::Int(v)) => *v,
                        Some(ColumnValue::Double(v)) => *v as i64,
                        Some(ColumnValue::Text(v)) => v.trim().parse::<i64>().unwrap_or(0),
                        _ => 0,
                    }
                });
                self.cpu.set_reg(0, value as u64);
            }
            "_sqlite3_column_double" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let value = with_statements(|map| {
                    match map
                        .get(&stmt)
                        .and_then(|entry| entry.columns.get(col.max(0) as usize))
                    {
                        Some(ColumnValue::Double(v)) => *v,
                        Some(ColumnValue::Int(v)) => *v as f64,
                        Some(ColumnValue::Text(v)) => v.trim().parse::<f64>().unwrap_or(0.0),
                        _ => 0.0,
                    }
                });
                self.cpu.set_vector_reg(0, [value.to_bits(), 0]);
            }
            "_sqlite3_column_text" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let ptr = self.sqlite_column_text_ptr(stmt, col)?;
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_column_blob" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let blob = with_statements(|map| {
                    map.get(&stmt)
                        .and_then(|entry| match entry.columns.get(col.max(0) as usize) {
                            Some(ColumnValue::Blob(v)) => Some(v.clone()),
                            Some(ColumnValue::Text(v)) => Some(v.as_bytes().to_vec()),
                            _ => None,
                        })
                });
                let ptr = match blob {
                    Some(bytes) if !bytes.is_empty() => self.sqlite_alloc_bytes(&bytes, true)?,
                    _ => 0,
                };
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_column_bytes" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let bytes = with_statements(|map| {
                    match map
                        .get(&stmt)
                        .and_then(|entry| entry.columns.get(col.max(0) as usize))
                    {
                        Some(ColumnValue::Text(v)) => v.len() as i32,
                        Some(ColumnValue::Blob(v)) => v.len() as i32,
                        Some(ColumnValue::Int(_)) => 8,
                        Some(ColumnValue::Double(_)) => 8,
                        _ => 0,
                    }
                });
                self.cpu.set_reg(0, bytes as u64);
            }
            "_sqlite3_column_type" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let ty = with_statements(|map| {
                    match map
                        .get(&stmt)
                        .and_then(|entry| entry.columns.get(col.max(0) as usize))
                    {
                        Some(ColumnValue::Int(_)) => 1,
                        Some(ColumnValue::Double(_)) => 2,
                        Some(ColumnValue::Text(_)) => 3,
                        Some(ColumnValue::Blob(_)) => 4,
                        Some(ColumnValue::Null) | None => 5,
                    }
                });
                self.cpu.set_reg(0, ty as u64);
            }
            "_sqlite3_column_name" => {
                let stmt = self.cpu.reg(0);
                let col = self.cpu.reg(1) as i32;
                let ptr = self.sqlite_column_name_ptr(stmt, col)?;
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_errmsg" => {
                let db = self.cpu.reg(0);
                let (msg, cached) = with_errors(|map| {
                    map.get(&db)
                        .map(|entry| (entry.msg.clone(), entry.guest_ptr))
                        .unwrap_or((String::new(), 0))
                });
                let ptr = if cached != 0 {
                    cached
                } else {
                    let text = if msg.is_empty() {
                        "not an error".to_string()
                    } else {
                        msg
                    };
                    let ptr = self.sqlite_alloc_bytes(text.as_bytes(), true)?;
                    with_errors(|map| {
                        if let Some(entry) = map.get_mut(&db) {
                            entry.guest_ptr = ptr;
                        }
                    });
                    ptr
                };
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_errcode" => {
                let db = self.cpu.reg(0);
                let code = with_errors(|map| map.get(&db).map(|e| e.code).unwrap_or(SQLITE_OK));
                self.cpu.set_reg(0, code as u64);
            }
            "_sqlite3_changes" => {
                let db = self.cpu.reg(0);
                let changes =
                    with_connections(|map| map.get(&db).map(|c| c.changes() as i32).unwrap_or(0));
                self.cpu.set_reg(0, changes as u64);
            }
            "_sqlite3_total_changes" => {
                let db = self.cpu.reg(0);
                let changes =
                    with_connections(|map| map.get(&db).map(|c| c.changes() as i32).unwrap_or(0));
                self.cpu.set_reg(0, changes as u64);
            }
            "_sqlite3_last_insert_rowid" => {
                let db = self.cpu.reg(0);
                let id = with_connections(|map| {
                    map.get(&db).map(|c| c.last_insert_rowid()).unwrap_or(0)
                });
                self.cpu.set_reg(0, id as u64);
            }
            "_sqlite3_free" => {
                let ptr = self.cpu.reg(0);
                if ptr != 0 {
                    self.heap_release(ptr);
                }
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_malloc" | "_sqlite3_malloc64" => {
                let size = self.cpu.reg(0);
                let ptr = if size == 0 {
                    0
                } else {
                    self.alloc_heap(size, 8)?
                };
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_busy_timeout" | "_sqlite3_busy_handler" => {
                self.cpu.set_reg(0, SQLITE_OK as u64);
            }
            "_sqlite3_commit_hook" | "_sqlite3_rollback_hook" | "_sqlite3_update_hook" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_trace" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_trace_v2"
            | "_sqlite3_create_function"
            | "_sqlite3_create_function_v2"
            | "_sqlite3_create_collation_v2" => {
                self.cpu.set_reg(0, SQLITE_OK as u64);
            }
            "_sqlite3_interrupt" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_sleep" => {
                let ms = self.cpu.reg(0);
                if ms > 0 && ms < 60_000 {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                self.cpu.set_reg(0, ms);
            }
            "_sqlite3_libversion" => {
                let ptr = self.sqlite_alloc_cached_string("3.42.0")?;
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_threadsafe" => {
                self.cpu.set_reg(0, 1);
            }
            "_sqlite3_db_readonly" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_sql" => {
                let stmt = self.cpu.reg(0);
                let ptr =
                    with_statements(|map| map.get(&stmt).map(|e| e.sql_guest_ptr).unwrap_or(0));
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_expanded_sql" => {
                let stmt = self.cpu.reg(0);
                let sql = with_statements(|map| {
                    map.get(&stmt).map(|e| e.sql.clone()).unwrap_or_default()
                });
                let ptr = self.sqlite_alloc_bytes(sql.as_bytes(), true)?;
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_db_filename" => {
                let db = self.cpu.reg(0);
                let _name = self.cpu.reg(1);
                let path = with_connections(|map| {
                    map.get(&db)
                        .and_then(|c| c.path().map(str::to_owned))
                        .unwrap_or_default()
                });
                let ptr = if path.is_empty() {
                    0
                } else {
                    self.sqlite_alloc_cached_string(&path)?
                };
                self.cpu.set_reg(0, ptr);
            }
            "_sqlite3_next_stmt" => {
                let db = self.cpu.reg(0);
                let prev = self.cpu.reg(1);
                let next = with_statements(|map| {
                    let mut found = 0u64;
                    if prev == 0 {
                        found = map
                            .iter()
                            .find(|(_, entry)| entry.db_handle == db)
                            .map(|(handle, _)| *handle)
                            .unwrap_or(0);
                    } else {
                        let prev_db = map.get(&prev).map(|e| e.db_handle);
                        if prev_db == Some(db) {
                            let mut after = false;
                            for (handle, entry) in map.iter() {
                                if after && entry.db_handle == db {
                                    found = *handle;
                                    break;
                                }
                                if *handle == prev {
                                    after = true;
                                }
                            }
                        }
                    }
                    found
                });
                self.cpu.set_reg(0, next);
            }
            "_sqlite3_user_data"
            | "_sqlite3_value_int64"
            | "_sqlite3_value_double"
            | "_sqlite3_value_text"
            | "_sqlite3_value_blob"
            | "_sqlite3_value_bytes"
            | "_sqlite3_value_type" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_result_int64"
            | "_sqlite3_result_double"
            | "_sqlite3_result_text"
            | "_sqlite3_result_blob"
            | "_sqlite3_result_null" => {
                self.cpu.set_reg(0, 0);
            }
            "_sqlite3_mprintf" => {
                // Variadic formatting is not needed by SQLite.swift's normal
                // path. Returning NULL matches a failed allocation.
                self.cpu.set_reg(0, 0);
            }
            _ => {
                // Remaining imports (mostly hook/function helpers that
                // SQLite.swift
                // only references from unexecuted code paths) behave like a
                // successful no-op rather than a missing symbol.
                if self.sqlite_trace() {
                    eprintln!(
                        "[sqlite] unimplemented {name} args={:x?}",
                        (0..6).map(|i| self.cpu.reg(i)).collect::<Vec<_>>()
                    );
                }
                self.cpu.set_reg(0, SQLITE_OK as u64);
            }
        }
        Ok(true)
    }
}

enum StepOutcome {
    Row(Vec<ColumnValue>),
    Done,
}
