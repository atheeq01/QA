//! One private SQL Server LocalDB instance per desktop run.
use super::*;
use std::hash::{BuildHasher, RandomState};

fn tool(subdir: &str, name: &str) -> Result<PathBuf, String> {
    let base = std::env::var_os("ProgramFiles").ok_or("Missing ProgramFiles.")?;
    let mut paths = fs::read_dir(
        PathBuf::from(base)
            .join("Microsoft SQL Server")
            .join(subdir),
    )
    .into_iter()
    .flatten()
    .flatten()
    .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
    .map(|e| e.path().join("Tools/Binn").join(name))
    .filter(|p| p.is_file())
    .collect::<Vec<_>>();
    paths.sort();
    paths.pop().ok_or_else(|| format!("Desktop QA requires {name} under Microsoft SQL Server in Program Files. No existing database will be used."))
}

fn execute(program: &Path, args: &[&str], step: &str) -> Result<(), String> {
    let mut cmd = Command::new(program);
    runtime::apply_sanitized_env(&mut cmd);
    for key in [
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "USERNAME",
        "USERDOMAIN",
        "COMPUTERNAME",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    runtime::configure_detached_stdio_and_flags(&mut cmd);
    let mut child = cmd
        .current_dir(program.parent().unwrap())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot {step}: {e}"))?;
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(format!(
                    "Could not {step} ({status}). Check SQL Server LocalDB and ODBC sqlcmd."
                ));
            }
            Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(75)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Timeout or process error while trying to {step}."));
            }
        }
    }
}

fn instance_path(name: &str) -> Result<PathBuf, String> {
    let local =
        std::env::var_os("LOCALAPPDATA").ok_or("Missing Windows local app data directory.")?;
    Ok(PathBuf::from(local)
        .join("Microsoft/Microsoft SQL Server Local DB/Instances")
        .join(name))
}

pub(in crate::universal_qa) struct Database {
    manager: PathBuf,
    name: String,
    owned: bool,
}

impl Database {
    pub(super) fn create(root: &Path) -> Result<Self, String> {
        let manager = tool("", "SqlLocalDB.exe")?;
        let client = tool("Client SDK/ODBC", "SQLCMD.EXE")?;
        let name = format!("Forge_{:016x}", RandomState::new().hash_one(root));
        let logs = instance_path(&name)?;
        if logs.try_exists().map_err(|e| e.to_string())? {
            return Err("Refusing to reuse an existing LocalDB instance directory.".into());
        }
        let mut db = Self {
            manager,
            name,
            owned: false,
        };
        execute(
            &db.manager,
            &["create", &db.name],
            "create a disposable LocalDB instance",
        )?;
        db.owned = true;
        let setup = (|| {
            execute(
                &db.manager,
                &["start", &db.name],
                "start the disposable LocalDB instance",
            )?;
            let dir = root
                .to_str()
                .ok_or("Invalid temporary directory.")?
                .replace('\'', "''");
            let query = format!(
                r"CREATE DATABASE [ForgeTest] ON PRIMARY (NAME=ForgeTest,FILENAME=N'{dir}\test.mdf') LOG ON (NAME=ForgeLog,FILENAME=N'{dir}\test.ldf')"
            );
            db.query(&client, "master", &query)?;
            db.query(&client,"ForgeTest","IF DB_NAME() <> 'ForgeTest' OR SERVERPROPERTY('IsLocalDB') <> 1 THROW 50000, 'Unexpected target', 1;")
        })();
        if let Err(e) = setup {
            if !db.cleanup() {
                return Err(format!("{e} Check cleanup of {}.", db.name));
            }
            return Err(e);
        }
        Ok(db)
    }

    fn query(&self, client: &Path, catalog: &str, sql: &str) -> Result<(), String> {
        execute(
            client,
            &[
                "-S",
                &format!(r"(localdb)\{}", self.name),
                "-E",
                "-b",
                "-X",
                "-x",
                "-l",
                "8",
                "-t",
                "12",
                "-d",
                catalog,
                "-Q",
                sql,
            ],
            "prepare or verify the fresh LocalDB database",
        )
    }

    // Query only this run's catalog. Require a unique entity table and name
    // column, and quote catalog identifiers even though the input is synthetic.
    pub(in crate::universal_qa) fn record_count(&self, entity: &str, marker: &str) -> Option<i64> {
        if entity.is_empty()
            || !marker.starts_with("QA")
            || !entity
                .bytes()
                .chain(marker.bytes())
                .all(|b| b.is_ascii_alphanumeric())
        {
            return None;
        }
        let client = tool("Client SDK/ODBC", "SQLCMD.EXE").ok()?;
        let base = entity.strip_suffix("item").unwrap_or(entity);
        [0,1].into_iter().find(|expected|{
            let sql=format!(r"SET NOCOUNT ON;
                DECLARE @q nvarchar(max), @n int;
                SELECT @q=N'SELECT @n=COUNT(*) FROM (SELECT TOP (2) 1 AS hit FROM '
                  +QUOTENAME(SCHEMA_NAME(t.schema_id))+N'.'+QUOTENAME(t.name)
                  +N' WHERE '+QUOTENAME(c.name)+N'=@marker) AS hits'
                FROM sys.tables t JOIN sys.columns c ON t.object_id=c.object_id
                WHERE LOWER(REPLACE(t.name,'_','')) IN ('{entity}','{entity}s','{base}','{base}s')
                  AND LOWER(REPLACE(c.name,'_','')) IN ('name','customername','{entity}name')
                  AND c.system_type_id IN (167,175,231,239);
                IF @@ROWCOUNT<>1 THROW 50000,'Ambiguous schema',1;
                EXEC sys.sp_executesql @q,N'@marker nvarchar(256), @n int OUTPUT',N'{marker}',@n OUTPUT;
                IF @n IS NULL OR @n<>{expected} THROW 50000,'Unexpected count',1;");
            self.query(&client,"ForgeTest",&sql).is_ok()
        })
    }

    // Only the staged app receives this run's Application Name. The sqlcmd
    // verifier does not. Provisioning requires both a tagged client and the
    // expected account schema on this run's fresh catalog.
    pub(super) fn check_accounts(&self, created: Option<&str>) -> Result<(), String> {
        let predicate = match created {
            None => "EXISTS (SELECT 1 FROM dbo.Users)".to_string(),
            Some(name)
                if name.starts_with("QA") && name.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                format!(
                    "(SELECT COUNT(*) FROM dbo.Users) <> 1 OR NOT EXISTS (SELECT 1 FROM dbo.Users WHERE Username=N'{name}' AND Role=N'Admin' AND IsActive=1 AND LEN(PasswordHash)>0)"
                )
            }
            _ => return Err("Unexpected test account identifier.".into()),
        };
        let sql=format!("IF NOT EXISTS (SELECT 1 FROM sys.dm_exec_sessions WHERE database_id=DB_ID() AND program_name=N'{}' AND is_user_process=1) THROW 50000,'No test client',1;
            IF OBJECT_ID('dbo.Users','U') IS NULL OR COL_LENGTH('dbo.Users','Username') IS NULL OR COL_LENGTH('dbo.Users','PasswordHash') IS NULL OR COL_LENGTH('dbo.Users','Role') IS NULL OR COL_LENGTH('dbo.Users','IsActive') IS NULL THROW 50000,'Unknown test schema',1;
            IF {predicate} THROW 50000,'Unexpected account state',1;",self.name);
        self.query(&tool("Client SDK/ODBC", "SQLCMD.EXE")?, "ForgeTest", &sql)
    }

    pub(super) fn connection(&self) -> String {
        format!(
            r"Server=(localdb)\{};Database=ForgeTest;Integrated Security=True;Encrypt=False;Connect Timeout=10;Application Name={}",
            self.name, self.name
        )
    }

    pub(super) fn cleanup(&mut self) -> bool {
        if self.owned {
            let _ = execute(
                &self.manager,
                &["stop", &self.name, "-k"],
                "stop disposable LocalDB",
            );
            self.owned = execute(
                &self.manager,
                &["delete", &self.name],
                "delete disposable LocalDB",
            )
            .is_err();
            // LocalDB delete leaves diagnostic logs in the instance directory.
            if !self.owned
                && let Ok(dir) = instance_path(&self.name)
            {
                match fs::remove_dir_all(dir) {
                    Ok(()) => (),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(_) => return false,
                }
            }
        }
        !self.owned
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        self.cleanup();
    }
}
