mod goals;
mod meals;
pub mod meds;
mod metrics;
pub mod migrate;
mod notes;

use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;
use std::time::Duration;

pub struct Database {
    pub(crate) conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }

        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path)?.permissions();
            if perms.mode() & 0o777 != 0o600 {
                perms.set_mode(0o600);
                std::fs::set_permissions(path, perms)?;
            }
        }
        let db = Self { conn };
        migrate::run(&db.conn)?;
        Ok(db)
    }

    /// Execute `f` inside a `BEGIN IMMEDIATE` transaction, committing on `Ok`
    /// and rolling back automatically on error or panic.
    pub(crate) fn with_immediate_tx<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        struct RollbackGuard<'a> {
            conn: &'a Connection,
            committed: bool,
        }
        impl Drop for RollbackGuard<'_> {
            fn drop(&mut self) {
                if !self.committed {
                    let _ = self.conn.execute_batch("ROLLBACK");
                }
            }
        }

        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let mut guard = RollbackGuard {
            conn: &self.conn,
            committed: false,
        };
        let out = f(&self.conn)?;
        self.conn.execute_batch("COMMIT")?;
        guard.committed = true;
        Ok(out)
    }
}
